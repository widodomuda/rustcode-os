use os_common::net::{ProxyScheme, ProxyUrl};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
#[cfg(test)]
use std::sync::RwLock;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum ActiveRoute {
    Direct,
    Upstream(ProxyUrl),
    TorSocks(String),
}

pub trait RouteProvider: Send + Sync + 'static {
    fn current_route(&self) -> ActiveRoute;
}

/// Starts a multithreaded local HTTP / HTTPS CONNECT proxy that dynamically
/// routes every new connection through whichever backend route is currently active.
pub fn spawn_local_http_proxy<R: RouteProvider>(
    bind_addr: String,
    provider: Arc<R>,
) -> io::Result<thread::JoinHandle<()>> {
    let listener = TcpListener::bind(&bind_addr)?;
    let handle = thread::spawn(move || {
        for incoming in listener.incoming() {
            match incoming {
                Ok(stream) => {
                    let prov = Arc::clone(&provider);
                    thread::spawn(move || {
                        let _ = handle_client(stream, prov);
                    });
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    });
    Ok(handle)
}

fn handle_client<R: RouteProvider>(mut client: TcpStream, provider: Arc<R>) -> io::Result<()> {
    let _ = client.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = client.set_write_timeout(Some(Duration::from_secs(30)));

    let mut reader = BufReader::new(client.try_clone()?);
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line)?;
    if n == 0 {
        return Ok(());
    }

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let read_n = reader.read_line(&mut line)?;
        if read_n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        headers.push(line);
    }

    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 3 {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
        return Ok(());
    }

    let method = parts[0];
    let target = parts[1];
    let version = parts[2];

    let route = provider.current_route();

    if method.eq_ignore_ascii_case("CONNECT") {
        let (dest_host, dest_port) = split_host_port(target, 443)?;
        match route {
            ActiveRoute::Direct => {
                let upstream = connect_direct(&dest_host, dest_port)?;
                client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
                client.flush()?;
                tunnel_bidirectional(client, upstream)
            }
            ActiveRoute::Upstream(proxy) => match proxy.scheme {
                ProxyScheme::Http => {
                    let mut upstream = connect_tcp(&proxy.addr())?;
                    let mut req = format!("CONNECT {}:{} {}\r\nHost: {}:{}\r\n", dest_host, dest_port, version, dest_host, dest_port);
                    if let Some(auth) = proxy.basic_auth_header() {
                        req.push_str(&format!("Proxy-Authorization: {}\r\n", auth));
                    }
                    req.push_str("\r\n");
                    upstream.write_all(req.as_bytes())?;
                    upstream.flush()?;

                    // Forward upstream response headers back to client
                    let mut up_reader = BufReader::new(upstream.try_clone()?);
                    let mut status_line = String::new();
                    up_reader.read_line(&mut status_line)?;
                    client.write_all(status_line.as_bytes())?;
                    loop {
                        let mut h = String::new();
                        let hn = up_reader.read_line(&mut h)?;
                        if hn == 0 {
                            break;
                        }
                        client.write_all(h.as_bytes())?;
                        if h == "\r\n" || h == "\n" {
                            break;
                        }
                    }
                    client.flush()?;
                    if !status_line.contains(" 200") {
                        return Ok(());
                    }
                    tunnel_bidirectional(client, upstream)
                }
                ProxyScheme::Socks5 => {
                    let upstream = connect_via_socks5(
                        &proxy.addr(),
                        proxy.username.as_deref(),
                        proxy.password.as_deref(),
                        &dest_host,
                        dest_port,
                    )?;
                    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
                    client.flush()?;
                    tunnel_bidirectional(client, upstream)
                }
            },
            ActiveRoute::TorSocks(tor_addr) => {
                let upstream = connect_via_socks5(&tor_addr, None, None, &dest_host, dest_port)?;
                client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
                client.flush()?;
                tunnel_bidirectional(client, upstream)
            }
        }
    } else {
        // Plain HTTP proxy request (e.g. GET http://example.com/path HTTP/1.1)
        let (dest_host, dest_port, rel_path) = parse_http_target(target, &headers)?;
        match route {
            ActiveRoute::Direct => {
                let mut upstream = connect_direct(&dest_host, dest_port)?;
                write_http_request(&mut upstream, method, &rel_path, version, &headers, None)?;
                tunnel_with_buffered_client(reader, client, upstream)
            }
            ActiveRoute::Upstream(proxy) => match proxy.scheme {
                ProxyScheme::Http => {
                    let mut upstream = connect_tcp(&proxy.addr())?;
                    let full_target = if target.starts_with("http://") {
                        target.to_string()
                    } else {
                        format!("http://{}:{}{}", dest_host, dest_port, rel_path)
                    };
                    write_http_request(
                        &mut upstream,
                        method,
                        &full_target,
                        version,
                        &headers,
                        proxy.basic_auth_header().as_deref(),
                    )?;
                    tunnel_with_buffered_client(reader, client, upstream)
                }
                ProxyScheme::Socks5 => {
                    let mut upstream = connect_via_socks5(
                        &proxy.addr(),
                        proxy.username.as_deref(),
                        proxy.password.as_deref(),
                        &dest_host,
                        dest_port,
                    )?;
                    write_http_request(&mut upstream, method, &rel_path, version, &headers, None)?;
                    tunnel_with_buffered_client(reader, client, upstream)
                }
            },
            ActiveRoute::TorSocks(tor_addr) => {
                let mut upstream =
                    connect_via_socks5(&tor_addr, None, None, &dest_host, dest_port)?;
                write_http_request(&mut upstream, method, &rel_path, version, &headers, None)?;
                tunnel_with_buffered_client(reader, client, upstream)
            }
        }
    }
}

fn write_http_request(
    upstream: &mut TcpStream,
    method: &str,
    target: &str,
    version: &str,
    headers: &[String],
    proxy_auth: Option<&str>,
) -> io::Result<()> {
    let mut out = format!("{} {} {}\r\n", method, target, version);
    for h in headers {
        let lower = h.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("proxy-authorization:") {
            continue;
        }
        out.push_str(h);
    }
    if let Some(auth) = proxy_auth {
        out.push_str(&format!("Proxy-Authorization: {}\r\n", auth));
    }
    out.push_str("\r\n");
    upstream.write_all(out.as_bytes())?;
    upstream.flush()
}

fn connect_tcp(addr: &str) -> io::Result<TcpStream> {
    let stream = TcpStream::connect(addr)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    Ok(stream)
}

fn connect_direct(host: &str, port: u16) -> io::Result<TcpStream> {
    connect_tcp(&format!("{}:{}", host, port))
}

/// RFC 1928 + RFC 1929 SOCKS5 client handshake (supports domain names, IPv4, optional user/pass).
pub fn connect_via_socks5(
    socks_addr: &str,
    username: Option<&str>,
    password: Option<&str>,
    dest_host: &str,
    dest_port: u16,
) -> io::Result<TcpStream> {
    let mut stream = connect_tcp(socks_addr)?;

    // 1. Greeting
    let use_auth = username.is_some();
    if use_auth {
        stream.write_all(&[0x05, 0x02, 0x00, 0x02])?;
    } else {
        stream.write_all(&[0x05, 0x01, 0x00])?;
    }
    stream.flush()?;

    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp)?;
    if resp[0] != 0x05 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid SOCKS5 server version",
        ));
    }
    match resp[1] {
        0x00 => {} // No auth required
        0x02 => {
            let user = username.unwrap_or("").as_bytes();
            let pass = password.unwrap_or("").as_bytes();
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len().min(255) as u8);
            auth_req.extend_from_slice(&user[..user.len().min(255)]);
            auth_req.push(pass.len().min(255) as u8);
            auth_req.extend_from_slice(&pass[..pass.len().min(255)]);
            stream.write_all(&auth_req)?;
            stream.flush()?;

            let mut auth_resp = [0u8; 2];
            stream.read_exact(&mut auth_resp)?;
            if auth_resp[1] != 0x00 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "SOCKS5 authentication rejected",
                ));
            }
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "SOCKS5 server has no acceptable auth method",
            ));
        }
    }

    // 2. CONNECT request using ATYP=0x03 (domain name — prevents DNS leak on Tor!)
    let host_bytes = dest_host.as_bytes();
    if host_bytes.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Destination hostname too long for SOCKS5",
        ));
    }
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&dest_port.to_be_bytes());
    stream.write_all(&req)?;
    stream.flush()?;

    // 3. Read reply header
    let mut reply_head = [0u8; 4];
    stream.read_exact(&mut reply_head)?;
    if reply_head[0] != 0x05 || reply_head[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 connect failed with code 0x{:02x}", reply_head[1]),
        ));
    }

    // Drain bound address + port
    match reply_head[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream.read_exact(&mut skip)?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut skip)?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream.read_exact(&mut skip)?;
        }
        _ => {}
    }

    Ok(stream)
}

fn tunnel_with_buffered_client(
    reader: BufReader<TcpStream>,
    client: TcpStream,
    mut upstream: TcpStream,
) -> io::Result<()> {
    // Flush any already-buffered request body bytes first
    let buffered = reader.buffer().to_vec();
    if !buffered.is_empty() {
        upstream.write_all(&buffered)?;
        upstream.flush()?;
    }
    drop(reader);
    tunnel_bidirectional(client, upstream)
}

fn tunnel_bidirectional(client: TcpStream, upstream: TcpStream) -> io::Result<()> {
    let mut c_read = client.try_clone()?;
    let mut u_write = upstream.try_clone()?;
    let mut u_read = upstream;
    let mut c_write = client;

    let t1 = thread::spawn(move || {
        let _ = io::copy(&mut c_read, &mut u_write);
        let _ = u_write.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut u_read, &mut c_write);
    let _ = c_write.shutdown(std::net::Shutdown::Write);
    let _ = t1.join();
    Ok(())
}

fn split_host_port(input: &str, default_port: u16) -> io::Result<(String, u16)> {
    if let Some((h, p)) = input.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Ok((h.to_string(), port));
        }
    }
    if input.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Empty target"));
    }
    Ok((input.to_string(), default_port))
}

fn parse_http_target(target: &str, headers: &[String]) -> io::Result<(String, u16, String)> {
    if let Some(rest) = target.strip_prefix("http://") {
        let (host_port, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = split_host_port(host_port, 80)?;
        return Ok((host, port, path.to_string()));
    }

    // Relative URI: read Host header
    for h in headers {
        if let Some(val) = h
            .strip_prefix("Host:")
            .or_else(|| h.strip_prefix("host:"))
        {
            let (host, port) = split_host_port(val.trim(), 80)?;
            return Ok((host, port, target.to_string()));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Missing Host header",
    ))
}

/// Loads proxies from a list file, ignoring blank lines and `#` comments.
pub fn load_proxy_list(path: &str) -> Vec<ProxyUrl> {
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(ProxyUrl::parse)
        .collect()
}

#[cfg(test)]
pub struct SimpleRouteProvider {
    pub route: RwLock<ActiveRoute>,
}

#[cfg(test)]
impl RouteProvider for SimpleRouteProvider {
    fn current_route(&self) -> ActiveRoute {
        self.route
            .read()
            .map(|g| g.clone())
            .unwrap_or(ActiveRoute::Direct)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_http_target_absolute_and_relative() {
        let (h, p, path) = parse_http_target("http://example.com:8080/test?x=1", &[]).unwrap();
        assert_eq!(h, "example.com");
        assert_eq!(p, 8080);
        assert_eq!(path, "/test?x=1");

        let headers = vec!["Host: api.ipify.org\r\n".to_string()];
        let (h2, p2, path2) = parse_http_target("/", &headers).unwrap();
        assert_eq!(h2, "api.ipify.org");
        assert_eq!(p2, 80);
        assert_eq!(path2, "/");
    }

    #[test]
    fn test_local_http_proxy_direct_forward() {
        // Spin up a tiny mock origin HTTP server
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut s, _)) = origin.accept() {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n198.51.100",
                );
            }
        });

        let provider = Arc::new(SimpleRouteProvider {
            route: RwLock::new(ActiveRoute::Direct),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = listener.local_addr().unwrap().to_string();
        drop(listener);

        let _handle = spawn_local_http_proxy(proxy_addr.clone(), provider).unwrap();
        thread::sleep(Duration::from_millis(50));

        let body = os_common::net::http_get_text(
            "127.0.0.1",
            origin_port,
            "/ip",
            Some(&proxy_addr),
            3,
        )
        .unwrap();
        assert_eq!(body, "198.51.100");
    }
}
