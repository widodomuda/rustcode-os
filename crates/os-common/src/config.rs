use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

/// Simple zero-dependency key=value configuration store.
#[derive(Debug, Clone, Default)]
pub struct KvConfig {
    pub values: BTreeMap<String, String>,
}

impl KvConfig {
    pub fn parse(content: &str) -> Self {
        let mut values = BTreeMap::new();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                values.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        Self { values }
    }

    pub fn load<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let content = fs::read_to_string(path)?;
        Ok(Self::parse(&content))
    }

    pub fn save<P: AsRef<Path>>(&self, path: P, header: &str) -> io::Result<()> {
        if let Some(parent) = path.as_ref().parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        if !header.is_empty() {
            for line in header.lines() {
                out.push_str("# ");
                out.push_str(line);
                out.push('\n');
            }
        }
        for (k, v) in &self.values {
            out.push_str(k);
            out.push_str(" = ");
            out.push_str(v);
            out.push('\n');
        }
        fs::write(path, out)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|s| s.as_str())
    }

    pub fn get_or(&self, key: &str, default: &str) -> String {
        self.values
            .get(key)
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| default.to_string())
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        match self.get(key) {
            Some("true" | "1" | "yes" | "on") => true,
            Some("false" | "0" | "no" | "off") => false,
            _ => default,
        }
    }

    pub fn get_u64(&self, key: &str, default: u64) -> u64 {
        self.get(key)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(default)
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.values.insert(key.into(), value.into());
    }
}

#[derive(Debug, Clone)]
pub struct OsConfig {
    pub hostname: String,
    pub dns_primary: String,
    pub dns_secondary: String,
    pub timezone: String,
    pub interface: String,
    pub opencode_bin: String,
    pub opencode_repo: String,
    pub data_dir: String,
    pub auto_dhcp: bool,
    pub auto_start_rotator: bool,
}

impl Default for OsConfig {
    fn default() -> Self {
        Self {
            hostname: "rustcode-os".into(),
            dns_primary: "1.1.1.1".into(),
            dns_secondary: "8.8.8.8".into(),
            timezone: "UTC".into(),
            interface: "eth0".into(),
            opencode_bin: "/usr/local/bin/opencode".into(),
            opencode_repo: "anomalyco/opencode".into(),
            data_dir: "/data".into(),
            auto_dhcp: true,
            auto_start_rotator: true,
        }
    }
}

impl OsConfig {
    pub fn load_or_default<P: AsRef<Path>>(path: P) -> Self {
        let kv = KvConfig::load(path).unwrap_or_default();
        let d = Self::default();
        Self {
            hostname: kv.get_or("hostname", &d.hostname),
            dns_primary: kv.get_or("dns_primary", &d.dns_primary),
            dns_secondary: kv.get_or("dns_secondary", &d.dns_secondary),
            timezone: kv.get_or("timezone", &d.timezone),
            interface: kv.get_or("interface", &d.interface),
            opencode_bin: kv.get_or("opencode_bin", &d.opencode_bin),
            opencode_repo: kv.get_or("opencode_repo", &d.opencode_repo),
            data_dir: kv.get_or("data_dir", &d.data_dir),
            auto_dhcp: kv.get_bool("auto_dhcp", d.auto_dhcp),
            auto_start_rotator: kv.get_bool("auto_start_rotator", d.auto_start_rotator),
        }
    }

    pub fn to_kv(&self) -> KvConfig {
        let mut kv = KvConfig::default();
        kv.set("hostname", &self.hostname);
        kv.set("dns_primary", &self.dns_primary);
        kv.set("dns_secondary", &self.dns_secondary);
        kv.set("timezone", &self.timezone);
        kv.set("interface", &self.interface);
        kv.set("opencode_bin", &self.opencode_bin);
        kv.set("opencode_repo", &self.opencode_repo);
        kv.set("data_dir", &self.data_dir);
        kv.set("auto_dhcp", if self.auto_dhcp { "true" } else { "false" });
        kv.set(
            "auto_start_rotator",
            if self.auto_start_rotator { "true" } else { "false" },
        );
        kv
    }
}

#[derive(Debug, Clone)]
pub struct RotatorConfig {
    pub mode: String,
    pub strategy: String,
    pub interval_secs: u64,
    pub local_http_bind: String,
    pub local_socks_bind: String,
    pub socket_path: String,
    pub env_file: String,
    pub proxy_list_file: String,
    pub tor_socks_addr: String,
    pub tor_control_addr: String,
    pub tor_control_password: String,
    pub tor_cookie_file: String,
    pub wireguard_dir: String,
    pub wireguard_iface: String,
    pub net_iface: String,
}

impl Default for RotatorConfig {
    fn default() -> Self {
        Self {
            mode: "proxy_pool".into(),
            strategy: "round_robin".into(),
            interval_secs: 300,
            local_http_bind: "127.0.0.1:8118".into(),
            local_socks_bind: "127.0.0.1:1080".into(),
            socket_path: "/run/ip-rotator.sock".into(),
            env_file: "/run/ip-rotator.env".into(),
            proxy_list_file: "/etc/rustcode/proxies.list".into(),
            tor_socks_addr: "127.0.0.1:9050".into(),
            tor_control_addr: "127.0.0.1:9051".into(),
            tor_control_password: String::new(),
            tor_cookie_file: "/var/lib/tor/control_auth_cookie".into(),
            wireguard_dir: "/etc/rustcode/wireguard".into(),
            wireguard_iface: "wg0".into(),
            net_iface: "eth0".into(),
        }
    }
}

impl RotatorConfig {
    pub fn load_or_default<P: AsRef<Path>>(path: P) -> Self {
        let kv = KvConfig::load(path).unwrap_or_default();
        let d = Self::default();
        Self {
            mode: kv.get_or("mode", &d.mode),
            strategy: kv.get_or("strategy", &d.strategy),
            interval_secs: kv.get_u64("interval_secs", d.interval_secs),
            local_http_bind: kv.get_or("local_http_bind", &d.local_http_bind),
            local_socks_bind: kv.get_or("local_socks_bind", &d.local_socks_bind),
            socket_path: kv.get_or("socket_path", &d.socket_path),
            env_file: kv.get_or("env_file", &d.env_file),
            proxy_list_file: kv.get_or("proxy_list_file", &d.proxy_list_file),
            tor_socks_addr: kv.get_or("tor_socks_addr", &d.tor_socks_addr),
            tor_control_addr: kv.get_or("tor_control_addr", &d.tor_control_addr),
            tor_control_password: kv
                .get("tor_control_password")
                .unwrap_or(&d.tor_control_password)
                .to_string(),
            tor_cookie_file: kv.get_or("tor_cookie_file", &d.tor_cookie_file),
            wireguard_dir: kv.get_or("wireguard_dir", &d.wireguard_dir),
            wireguard_iface: kv.get_or("wireguard_iface", &d.wireguard_iface),
            net_iface: kv.get_or("net_iface", &d.net_iface),
        }
    }

    pub fn to_kv(&self) -> KvConfig {
        let mut kv = KvConfig::default();
        kv.set("mode", &self.mode);
        kv.set("strategy", &self.strategy);
        kv.set("interval_secs", self.interval_secs.to_string());
        kv.set("local_http_bind", &self.local_http_bind);
        kv.set("local_socks_bind", &self.local_socks_bind);
        kv.set("socket_path", &self.socket_path);
        kv.set("env_file", &self.env_file);
        kv.set("proxy_list_file", &self.proxy_list_file);
        kv.set("tor_socks_addr", &self.tor_socks_addr);
        kv.set("tor_control_addr", &self.tor_control_addr);
        kv.set("tor_control_password", &self.tor_control_password);
        kv.set("tor_cookie_file", &self.tor_cookie_file);
        kv.set("wireguard_dir", &self.wireguard_dir);
        kv.set("wireguard_iface", &self.wireguard_iface);
        kv.set("net_iface", &self.net_iface);
        kv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_kv_parse_and_defaults() {
        let raw = "
# comment
hostname = my-rust-box
auto_dhcp = false
interval_secs = 42
";
        let kv = KvConfig::parse(raw);
        assert_eq!(kv.get("hostname"), Some("my-rust-box"));
        assert!(!kv.get_bool("auto_dhcp", true));
        assert_eq!(kv.get_u64("interval_secs", 10), 42);
        assert_eq!(kv.get_or("missing", "fallback"), "fallback");
    }
}
