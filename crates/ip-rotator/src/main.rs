mod dhcp_mac;
mod proxy_pool;
mod tor;
mod wireguard;

use os_common::config::RotatorConfig;
use os_common::net::{fetch_public_ip, random_u64, ProxyUrl};
use os_common::ROTATOR_CONF_PATH;
use proxy_pool::{load_proxy_list, spawn_local_http_proxy, ActiveRoute, RouteProvider};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct DaemonState {
    config: RotatorConfig,
    proxies: Vec<ProxyUrl>,
    proxy_index: usize,
    wg_index: usize,
    rotation_count: u64,
    last_rotation_msg: String,
    last_rotation_unix: u64,
}

impl DaemonState {
    fn new(config: RotatorConfig) -> Self {
        let proxies = load_proxy_list(&config.proxy_list_file);
        Self {
            config,
            proxies,
            proxy_index: 0,
            wg_index: 0,
            rotation_count: 0,
            last_rotation_msg: "initialized".into(),
            last_rotation_unix: now_unix(),
        }
    }

    fn compute_route(&self) -> ActiveRoute {
        match self.config.mode.as_str() {
            "proxy_pool" => {
                if self.proxies.is_empty() {
                    ActiveRoute::Direct
                } else {
                    let idx = self.proxy_index % self.proxies.len();
                    ActiveRoute::Upstream(self.proxies[idx].clone())
                }
            }
            "tor" => ActiveRoute::TorSocks(self.config.tor_socks_addr.clone()),
            _ => ActiveRoute::Direct,
        }
    }

    fn active_target_desc(&self) -> String {
        match self.config.mode.as_str() {
            "proxy_pool" => {
                if self.proxies.is_empty() {
                    "direct (proxy pool empty)".into()
                } else {
                    let idx = self.proxy_index % self.proxies.len();
                    format!(
                        "[{}/{}] {}",
                        idx + 1,
                        self.proxies.len(),
                        self.proxies[idx].display_redacted()
                    )
                }
            }
            "tor" => format!(
                "socks5://{} (control: {})",
                self.config.tor_socks_addr, self.config.tor_control_addr
            ),
            "wireguard" => {
                let profiles = wireguard::list_wireguard_profiles(&self.config.wireguard_dir);
                if profiles.is_empty() {
                    format!("none (add .conf in {})", self.config.wireguard_dir)
                } else {
                    let idx = self.wg_index % profiles.len();
                    format!(
                        "[{}/{}] {}",
                        idx + 1,
                        profiles.len(),
                        profiles[idx]
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                    )
                }
            }
            "dhcp_mac" => format!("interface {}", self.config.net_iface),
            "direct" => "direct (no proxy)".into(),
            other => format!("unknown mode '{}'", other),
        }
    }

    fn write_env_file(&self) {
        let proxy_url = format!("http://{}", self.config.local_http_bind);
        let content = match self.config.mode.as_str() {
            "proxy_pool" | "tor" => format!(
                "HTTP_PROXY={p}\nHTTPS_PROXY={p}\nALL_PROXY={p}\nhttp_proxy={p}\nhttps_proxy={p}\nall_proxy={p}\nNO_PROXY=localhost,127.0.0.1,::1\n",
                p = proxy_url
            ),
            _ => String::from(
                "HTTP_PROXY=\nHTTPS_PROXY=\nALL_PROXY=\nhttp_proxy=\nhttps_proxy=\nall_proxy=\nNO_PROXY=localhost,127.0.0.1,::1\n",
            ),
        };
        if let Some(parent) = Path::new(&self.config.env_file).parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&self.config.env_file, content);
    }

    fn persist_config(&self) {
        let _ = self
            .config
            .to_kv()
            .save(ROTATOR_CONF_PATH, "RustCodeOS Modular IP Rotator Configuration");
    }

    fn rotate_now(&mut self) -> Result<String, String> {
        let msg = match self.config.mode.as_str() {
            "proxy_pool" => {
                self.proxies = load_proxy_list(&self.config.proxy_list_file);
                if self.proxies.is_empty() {
                    "Proxy pool is empty (running in direct fallback). Add proxies via: ip-rotator add-proxy http://host:port".into()
                } else {
                    let next_idx = if self.config.strategy == "random" && self.proxies.len() > 1 {
                        let mut r = (random_u64() as usize) % self.proxies.len();
                        if r == self.proxy_index {
                            r = (r + 1) % self.proxies.len();
                        }
                        r
                    } else {
                        (self.proxy_index + 1) % self.proxies.len()
                    };
                    self.proxy_index = next_idx;
                    format!(
                        "Proxy pool rotated to [{}/{}] {}",
                        next_idx + 1,
                        self.proxies.len(),
                        self.proxies[next_idx].display_redacted()
                    )
                }
            }
            "tor" => tor::rotate_tor_circuit(
                &self.config.tor_control_addr,
                &self.config.tor_control_password,
                &self.config.tor_cookie_file,
            )
            .map_err(|e| e.to_string())?,
            "wireguard" => wireguard::rotate_wireguard(
                &self.config.wireguard_dir,
                &self.config.wireguard_iface,
                &self.config.strategy,
                &mut self.wg_index,
            )
            .map_err(|e| e.to_string())?,
            "dhcp_mac" => {
                dhcp_mac::rotate_dhcp_mac(&self.config.net_iface).map_err(|e| e.to_string())?
            }
            "direct" => "Mode is 'direct' (no upstream IP rotation configured)".into(),
            other => return Err(format!("Unsupported mode: {}", other)),
        };

        self.rotation_count += 1;
        self.last_rotation_msg = msg.clone();
        self.last_rotation_unix = now_unix();
        self.write_env_file();
        Ok(msg)
    }
}

struct SharedState {
    inner: RwLock<DaemonState>,
}

impl RouteProvider for SharedState {
    fn current_route(&self) -> ActiveRoute {
        self.inner
            .read()
            .map(|g| g.compute_route())
            .unwrap_or(ActiveRoute::Direct)
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_status(st: &DaemonState) -> String {
    format!(
        "status      : running\n\
         mode        : {}\n\
         strategy    : {}\n\
         interval    : {}s\n\
         local_proxy : http://{}\n\
         active      : {}\n\
         proxies     : {}\n\
         rotations   : {}\n\
         last_event  : {}\n\
         env_file    : {}",
        st.config.mode,
        st.config.strategy,
        st.config.interval_secs,
        st.config.local_http_bind,
        st.active_target_desc(),
        st.proxies.len(),
        st.rotation_count,
        st.last_rotation_msg,
        st.config.env_file,
    )
}

fn handle_ipc_command(cmd_line: &str, state: &Arc<SharedState>) -> String {
    let trimmed = cmd_line.trim();
    let mut parts = trimmed.splitn(2, ' ');
    let op = parts.next().unwrap_or("").to_ascii_uppercase();
    let arg = parts.next().unwrap_or("").trim();

    match op.as_str() {
        "STATUS" => {
            let guard = state.inner.read().unwrap();
            format_status(&guard)
        }
        "ROTATE" => {
            let mut guard = state.inner.write().unwrap();
            match guard.rotate_now() {
                Ok(msg) => format!("OK: {}", msg),
                Err(e) => format!("ERR: {}", e),
            }
        }
        "MODE" => {
            if !matches!(
                arg,
                "proxy_pool" | "tor" | "wireguard" | "dhcp_mac" | "direct"
            ) {
                return "ERR: valid modes are: proxy_pool, tor, wireguard, dhcp_mac, direct".into();
            }
            let mut guard = state.inner.write().unwrap();
            guard.config.mode = arg.to_string();
            guard.write_env_file();
            guard.persist_config();
            format!(
                "OK: mode switched to '{}' (active: {})",
                guard.config.mode,
                guard.active_target_desc()
            )
        }
        "INTERVAL" => match arg.parse::<u64>() {
            Ok(secs) => {
                let mut guard = state.inner.write().unwrap();
                guard.config.interval_secs = secs;
                guard.persist_config();
                if secs == 0 {
                    "OK: automatic rotation disabled (interval = 0s)".into()
                } else {
                    format!("OK: automatic rotation interval set to {}s", secs)
                }
            }
            Err(_) => "ERR: interval must be a non-negative integer (seconds)".into(),
        },
        "STRATEGY" => {
            if !matches!(arg, "round_robin" | "random") {
                return "ERR: valid strategies are: round_robin, random".into();
            }
            let mut guard = state.inner.write().unwrap();
            guard.config.strategy = arg.to_string();
            guard.persist_config();
            format!("OK: strategy set to '{}'", arg)
        }
        "ADD_PROXY" => match ProxyUrl::parse(arg) {
            Some(parsed) => {
                let mut guard = state.inner.write().unwrap();
                let list_file = guard.config.proxy_list_file.clone();
                if let Some(parent) = Path::new(&list_file).parent() {
                    let _ = fs::create_dir_all(parent);
                }
                match OpenOptions::new().create(true).append(true).open(&list_file) {
                    Ok(mut f) => {
                        let _ = writeln!(f, "{}", parsed.raw);
                        guard.proxies = load_proxy_list(&list_file);
                        format!(
                            "OK: added {} (total proxies: {})",
                            parsed.display_redacted(),
                            guard.proxies.len()
                        )
                    }
                    Err(e) => format!("ERR: failed writing {}: {}", list_file, e),
                }
            }
            None => {
                "ERR: invalid proxy URL. Use http://host:port, http://user:pass@host:port, or socks5://host:port".into()
            }
        },
        "CLEAR_PROXIES" => {
            let mut guard = state.inner.write().unwrap();
            let list_file = guard.config.proxy_list_file.clone();
            let _ = fs::write(&list_file, "# Cleared proxy list\n");
            guard.proxies.clear();
            guard.proxy_index = 0;
            "OK: proxy pool cleared (now in direct fallback)".into()
        }
        "LIST_PROXIES" => {
            let guard = state.inner.read().unwrap();
            if guard.proxies.is_empty() {
                "No upstream proxies configured (running in direct fallback).".into()
            } else {
                let mut lines = Vec::new();
                for (i, p) in guard.proxies.iter().enumerate() {
                    let marker = if i == (guard.proxy_index % guard.proxies.len()) {
                        "*"
                    } else {
                        " "
                    };
                    lines.push(format!("[{}] {}. {}", marker, i + 1, p.display_redacted()));
                }
                lines.join("\n")
            }
        }
        "RELOAD" => {
            let mut guard = state.inner.write().unwrap();
            let new_cfg = RotatorConfig::load_or_default(ROTATOR_CONF_PATH);
            guard.proxies = load_proxy_list(&new_cfg.proxy_list_file);
            guard.config = new_cfg;
            guard.write_env_file();
            format!(
                "OK: reloaded config (mode={}, proxies={})",
                guard.config.mode,
                guard.proxies.len()
            )
        }
        "TEST_IP" => {
            let (mode, local_bind) = {
                let guard = state.inner.read().unwrap();
                (guard.config.mode.clone(), guard.config.local_http_bind.clone())
            };
            let via = match mode.as_str() {
                "proxy_pool" | "tor" => Some(local_bind.as_str()),
                _ => None,
            };
            match fetch_public_ip(via) {
                Ok(ip) => format!("Public IP ({}): {}", mode, ip),
                Err(e) => format!("ERR: could not fetch public IP: {}", e),
            }
        }
        _ => format!("ERR: unknown command '{}'", trimmed),
    }
}

fn run_daemon() -> io::Result<()> {
    let config = RotatorConfig::load_or_default(ROTATOR_CONF_PATH);
    let sock_path = config.socket_path.clone();
    let http_bind = config.local_http_bind.clone();

    let state = Arc::new(SharedState {
        inner: RwLock::new(DaemonState::new(config)),
    });

    {
        let guard = state.inner.read().unwrap();
        guard.write_env_file();
    }

    // 1. Start local HTTP/CONNECT proxy listener
    let _proxy_thread = spawn_local_http_proxy(http_bind.clone(), Arc::clone(&state))?;

    // 2. Start periodic auto-rotation worker thread
    let auto_state = Arc::clone(&state);
    thread::spawn(move || {
        let mut last_tick = Instant::now();
        loop {
            thread::sleep(Duration::from_secs(2));
            let interval = {
                let g = auto_state.inner.read().unwrap();
                g.config.interval_secs
            };
            if interval > 0 && last_tick.elapsed() >= Duration::from_secs(interval) {
                last_tick = Instant::now();
                let mut g = auto_state.inner.write().unwrap();
                // Avoid spamming errors on empty proxy_pool / unavailable backends
                if g.config.mode == "proxy_pool" && g.proxies.len() <= 1 {
                    continue;
                }
                let _ = g.rotate_now();
            }
        }
    });

    // 3. Bind Unix control socket
    if let Some(parent) = Path::new(&sock_path).parent() {
        fs::create_dir_all(parent)?;
    }
    if Path::new(&sock_path).exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;

    for stream in listener.incoming() {
        if let Ok(mut sock) = stream {
            let st = Arc::clone(&state);
            thread::spawn(move || {
                let mut reader = BufReader::new(match sock.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                });
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    let reply = handle_ipc_command(&line, &st);
                    let _ = writeln!(sock, "{}", reply);
                    let _ = sock.flush();
                }
            });
        }
    }
    Ok(())
}

fn send_ipc(socket_path: &str, cmd: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket_path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "Cannot connect to ip-rotator daemon at {} ({}). Start it with: ip-rotator --daemon &",
                socket_path, e
            ),
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    writeln!(stream, "{}", cmd)?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);

    let mut out = String::new();
    io::Read::read_to_string(&mut stream, &mut out)?;
    Ok(out.trim_end().to_string())
}

fn print_usage() {
    println!(
        "RustCodeOS Modular IP Rotator\n\
         \n\
         Usage:\n\
         \tip-rotator --daemon                      Run background daemon + local proxy\n\
         \tip-rotator status                        Show current rotator status\n\
         \tip-rotator rotate                        Rotate IP address immediately\n\
         \tip-rotator mode <MODE>                   Switch backend: proxy_pool | tor | wireguard | dhcp_mac | direct\n\
         \tip-rotator interval <SECS>               Set auto-rotate interval (0 = manual only)\n\
         \tip-rotator strategy <round_robin|random> Set selection strategy\n\
         \tip-rotator add-proxy <URL>               Add upstream proxy (http://... or socks5://...)\n\
         \tip-rotator clear-proxies                 Clear upstream proxy pool\n\
         \tip-rotator list                          List configured proxies\n\
         \tip-rotator test-ip                       Check current public IP through active route\n\
         \tip-rotator reload                        Reload config files from /etc/rustcode"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return;
    }

    if args[0] == "--daemon" {
        if let Err(e) = run_daemon() {
            eprintln!("ip-rotator daemon failed: {}", e);
            std::process::exit(1);
        }
        return;
    }

    let cfg = RotatorConfig::load_or_default(ROTATOR_CONF_PATH);
    let ipc_cmd = match args[0].as_str() {
        "status" => "STATUS".to_string(),
        "rotate" => "ROTATE".to_string(),
        "mode" if args.len() >= 2 => format!("MODE {}", args[1]),
        "interval" if args.len() >= 2 => format!("INTERVAL {}", args[1]),
        "strategy" if args.len() >= 2 => format!("STRATEGY {}", args[1]),
        "add-proxy" if args.len() >= 2 => format!("ADD_PROXY {}", args[1]),
        "clear-proxies" => "CLEAR_PROXIES".to_string(),
        "list" | "list-proxies" => "LIST_PROXIES".to_string(),
        "reload" => "RELOAD".to_string(),
        "test-ip" => "TEST_IP".to_string(),
        "help" | "-h" | "--help" => {
            print_usage();
            return;
        }
        _ => {
            eprintln!("Invalid arguments: {:?}", args);
            print_usage();
            std::process::exit(1);
        }
    };

    match send_ipc(&cfg.socket_path, &ipc_cmd) {
        Ok(resp) => println!("{}", resp),
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    }
}
