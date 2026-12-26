use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02X}", b));
    }
    s
}

/// Connects to Tor ControlPort, authenticates (password, cookie file, or empty),
/// and issues `SIGNAL NEWNYM` to rotate to a new Tor exit circuit.
pub fn rotate_tor_circuit(
    control_addr: &str,
    password: &str,
    cookie_file: &str,
) -> io::Result<String> {
    let mut stream = TcpStream::connect(control_addr).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("Cannot connect to Tor ControlPort {}: {}", control_addr, e),
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let auth_cmd = if !password.is_empty() {
        format!("AUTHENTICATE \"{}\"\r\n", password.replace('"', "\\\""))
    } else if let Ok(cookie) = fs::read(cookie_file) {
        if !cookie.is_empty() {
            format!("AUTHENTICATE {}\r\n", hex_encode(&cookie))
        } else {
            "AUTHENTICATE \"\"\r\n".to_string()
        }
    } else {
        "AUTHENTICATE \"\"\r\n".to_string()
    };

    let mut reader = BufReader::new(stream.try_clone()?);

    stream.write_all(auth_cmd.as_bytes())?;
    stream.flush()?;
    let mut auth_reply = String::new();
    reader.read_line(&mut auth_reply)?;
    if !auth_reply.starts_with("250") {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Tor ControlPort AUTHENTICATE failed: {}", auth_reply.trim()),
        ));
    }

    stream.write_all(b"SIGNAL NEWNYM\r\n")?;
    stream.flush()?;
    let mut sig_reply = String::new();
    reader.read_line(&mut sig_reply)?;
    if !sig_reply.starts_with("250") {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("Tor SIGNAL NEWNYM failed: {}", sig_reply.trim()),
        ));
    }

    let _ = stream.write_all(b"QUIT\r\n");
    Ok(format!(
        "Tor circuit rotated via {} (SIGNAL NEWNYM -> {})",
        control_addr,
        sig_reply.trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn test_tor_control_protocol_newnym() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();

        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line1 = String::new();
            r.read_line(&mut line1).unwrap();
            assert!(line1.starts_with("AUTHENTICATE \"secret\""));
            s.write_all(b"250 OK\r\n").unwrap();

            let mut line2 = String::new();
            r.read_line(&mut line2).unwrap();
            assert_eq!(line2.trim(), "SIGNAL NEWNYM");
            s.write_all(b"250 OK\r\n").unwrap();
        });

        let msg = rotate_tor_circuit(&addr, "secret", "/nonexistent").unwrap();
        assert!(msg.contains("SIGNAL NEWNYM"));
        server.join().unwrap();
    }
}
