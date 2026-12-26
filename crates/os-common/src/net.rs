use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyScheme {
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyUrl {
    pub raw: String,
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyUrl {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
            (ProxyScheme::Http, r)
        } else if let Some(r) = trimmed.strip_prefix("socks5://") {
            (ProxyScheme::Socks5, r)
        } else if let Some(r) = trimmed.strip_prefix("socks5h://") {
            (ProxyScheme::Socks5, r)
        } else {
            return None;
        };

        let rest = rest.trim_end_matches('/');
        let (auth_part, host_port) = match rest.rsplit_once('@') {
            Some((a, hp)) => (Some(a), hp),
            None => (None, rest),
        };

        let (username, password) = match auth_part {
            Some(a) => match a.split_once(':') {
                Some((u, p)) => (Some(u.to_string()), Some(p.to_string())),
                None => (Some(a.to_string()), Some(String::new())),
            },
            None => (None, None),
        };

        let (host, port_str) = host_port.rsplit_once(':')?;
        let port = port_str.parse::<u16>().ok()?;
        if host.is_empty() {
            return None;
        }

        Some(Self {
            raw: trimmed.to_string(),
            scheme,
            host: host.to_string(),
            port,
            username,
            password,
        })
    }

    pub fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn display_redacted(&self) -> String {
        let scheme = match self.scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Socks5 => "socks5",
        };
        if self.username.is_some() {
            format!("{}://***@{}:{}", scheme, self.host, self.port)
        } else {
            format!("{}://{}:{}", scheme, self.host, self.port)
        }
    }

    pub fn basic_auth_header(&self) -> Option<String> {
        let user = self.username.as_ref()?;
        let pass = self.password.as_deref().unwrap_or("");
        let cred = format!("{}:{}", user, pass);
        Some(format!("Basic {}", base64_encode(cred.as_bytes())))
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn random_bytes(buf: &mut [u8]) {
    if let Ok(mut f) = File::open("/dev/urandom") {
        if f.read_exact(buf).is_ok() {
            return;
        }
    }
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5eed_1234_5678_9abc);
    for b in buf.iter_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = (seed & 0xff) as u8;
    }
}

pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    random_bytes(&mut b);
    u64::from_le_bytes(b)
}

/// Generates a valid locally-administered unicast MAC address (02:xx:xx:xx:xx:xx).
pub fn generate_random_mac() -> String {
    let mut bytes = [0u8; 6];
    random_bytes(&mut bytes);
    // Clear multicast bit (bit 0), set locally-administered bit (bit 1)
    bytes[0] = (bytes[0] & 0xfe) | 0x02;
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    )
}

#[derive(Debug, Clone)]
pub struct NetInterfaceInfo {
    pub name: String,
    pub mac: String,
    pub state: String,
    pub ipv4: Option<String>,
}

pub fn list_net_interfaces() -> Vec<NetInterfaceInfo> {
    let mut result = Vec::new();
    let entries = match fs::read_dir("/sys/class/net") {
        Ok(e) => e,
        Err(_) => return result,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let base = entry.path();
        let mac = fs::read_to_string(base.join("address"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".into());
        let state = fs::read_to_string(base.join("operstate"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".into());
        let ipv4 = get_iface_ipv4(&name);
        result.push(NetInterfaceInfo {
            name,
            mac,
            state,
            ipv4,
        });
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    result
}

pub fn get_iface_ipv4(iface: &str) -> Option<String> {
    let out = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", iface])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (idx, tok) in tokens.iter().enumerate() {
            if *tok == "inet" {
                if let Some(cidr) = tokens.get(idx + 1) {
                    return Some(cidr.to_string());
                }
            }
        }
    }
    None
}

/// Lightweight zero-dep HTTP/1.1 GET over plain TCP, optionally via an HTTP proxy.
pub fn http_get_text(
    host: &str,
    port: u16,
    path: &str,
    via_http_proxy: Option<&str>,
    timeout_secs: u64,
) -> io::Result<String> {
    let timeout = Duration::from_secs(timeout_secs);
    let (connect_addr, request_target) = match via_http_proxy {
        Some(proxy_addr) => (
            proxy_addr.to_string(),
            format!("http://{}:{}{}", host, port, path),
        ),
        None => (format!("{}:{}", host, port), path.to_string()),
    };

    let mut stream = TcpStream::connect(&connect_addr)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: RustCodeOS/0.1\r\nConnection: close\r\n\r\n",
        request_target, host
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    if let Some((_, body)) = text.split_once("\r\n\r\n") {
        Ok(body.trim().to_string())
    } else {
        Ok(text.trim().to_string())
    }
}

/// Checks external public IP using plain HTTP endpoints (works through HTTP proxy too).
pub fn fetch_public_ip(via_http_proxy: Option<&str>) -> io::Result<String> {
    let endpoints = [
        ("api.ipify.org", 80, "/"),
        ("icanhazip.com", 80, "/"),
        ("ifconfig.me", 80, "/ip"),
    ];
    let mut last_err = io::Error::new(io::ErrorKind::Other, "no endpoints tried");
    for (host, port, path) in endpoints {
        match http_get_text(host, port, path, via_http_proxy, 6) {
            Ok(ip) if !ip.is_empty() && ip.len() <= 64 && !ip.contains('<') => {
                return Ok(ip.lines().next().unwrap_or("").trim().to_string());
            }
            Ok(other) => {
                last_err = io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected response from {}: {}", host, other),
                );
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_proxy_url_parsing() {
        let p1 = ProxyUrl::parse("http://1.2.3.4:8080").unwrap();
        assert_eq!(p1.scheme, ProxyScheme::Http);
        assert_eq!(p1.host, "1.2.3.4");
        assert_eq!(p1.port, 8080);
        assert!(p1.username.is_none());

        let p2 = ProxyUrl::parse("socks5://alice:secret@proxy.local:1080/").unwrap();
        assert_eq!(p2.scheme, ProxyScheme::Socks5);
        assert_eq!(p2.host, "proxy.local");
        assert_eq!(p2.port, 1080);
        assert_eq!(p2.username.as_deref(), Some("alice"));
        assert_eq!(p2.password.as_deref(), Some("secret"));
        assert_eq!(p2.display_redacted(), "socks5://***@proxy.local:1080");
    }

    #[test]
    fn test_base64_encode() {
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
    }

    #[test]
    fn test_random_mac_format_and_unicast_local_bits() {
        let mac = generate_random_mac();
        let parts: Vec<&str> = mac.split(':').collect();
        assert_eq!(parts.len(), 6);
        let first = u8::from_str_radix(parts[0], 16).unwrap();
        assert_eq!(first & 0x01, 0, "must be unicast");
        assert_eq!(first & 0x02, 0x02, "must be locally administered");
    }
}
