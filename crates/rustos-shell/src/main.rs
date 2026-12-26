use os_common::config::{OsConfig, RotatorConfig};
use os_common::net::list_net_interfaces;
use os_common::sys::{read_kernel_version, read_meminfo, read_uptime_secs, system_poweroff, system_reboot};
use os_common::ui::{BOLD, CYAN, GREEN, RED, RESET, YELLOW};
use os_common::{OS_CONF_PATH, OS_NAME, OS_VERSION, ROTATOR_CONF_PATH};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::Command;

fn load_rotator_env() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let rcfg = RotatorConfig::load_or_default(ROTATOR_CONF_PATH);
    if let Ok(text) = fs::read_to_string(&rcfg.env_file) {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn apply_proxy_env(cmd: &mut Command) {
    let env_map = load_rotator_env();
    for (k, v) in env_map {
        if v.is_empty() {
            cmd.env_remove(&k);
        } else {
            cmd.env(&k, &v);
        }
    }
}

fn split_args(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;

    for ch in line.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escape = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

fn print_help() {
    println!(
        "{}{}RustCodeOS Shell Commands:{}\n\
         \n\
         {}OpenCode & Development:{}\n\
         \topencode [args...]           Launch OpenCode using active rotated IP proxy\n\
         \tsh                           Drop into POSIX BusyBox shell\n\
         \n\
         {}IP Rotation (Modular):{}\n\
         \trotate-ip                    Rotate IP immediately (shortcut for 'ip rotate')\n\
         \tip status                    Show IP rotator daemon status & active route\n\
         \tip mode <MODE>               Switch mode: proxy_pool | tor | wireguard | dhcp_mac | direct\n\
         \tip add-proxy <URL>           Add upstream HTTP/SOCKS5 proxy\n\
         \tip list                      List upstream proxies\n\
         \tip interval <SECS>           Set auto-rotate interval in seconds (0 = manual)\n\
         \tip test-ip                   Check external public IP through current route\n\
         \n\
         {}Fresh Install & System:{}\n\
         \tinstall [--disk /dev/vda]    Install RustCodeOS + OpenCode from scratch to a disk\n\
         \tfresh-install [--yes]        Factory reset: wipe state & fresh reinstall OS + OpenCode\n\
         \tsysinfo                      Show kernel, memory, network, opencode & rotator status\n\
         \tnet [status|dhcp|dns <IP>]   Network interface & DHCP management\n\
         \tcd <dir> / export K=V        Change directory / set environment variable\n\
         \treboot / poweroff            Reboot or shut down the OS\n\
         \thelp / exit                  Show this help or exit shell",
        BOLD, CYAN, RESET, BOLD, RESET, BOLD, RESET, BOLD, RESET
    );
}

fn cmd_sysinfo() {
    let cfg = OsConfig::load_or_default(OS_CONF_PATH);
    let kernel = read_kernel_version();
    let uptime = read_uptime_secs() as u64;
    let mem = read_meminfo();
    let ifaces = list_net_interfaces();

    println!("{}{}=== {} {} System Info ==={}", BOLD, CYAN, OS_NAME, OS_VERSION, RESET);
    println!("Hostname : {}", cfg.hostname);
    println!("Kernel   : Linux {}", kernel);
    println!("Uptime   : {}m {}s", uptime / 60, uptime % 60);
    println!(
        "Memory   : {} MiB used / {} MiB total ({} MiB available)",
        mem.used_mb, mem.total_mb, mem.available_mb
    );

    println!("\n{}Network Interfaces:{}", BOLD, RESET);
    for iface in ifaces {
        println!(
            "  - {:8} state={:7} mac={} ip={}",
            iface.name,
            iface.state,
            iface.mac,
            iface.ipv4.as_deref().unwrap_or("none")
        );
    }

    println!("\n{}OpenCode:{}", BOLD, RESET);
    if Path::new(&cfg.opencode_bin).exists() {
        let ver = Command::new(&cfg.opencode_bin)
            .arg("--version")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "installed".into());
        println!("  Binary  : {} ({}{}{})", cfg.opencode_bin, GREEN, ver, RESET);
    } else {
        println!("  Binary  : {}not installed{} (run 'fresh-install --reinstall-opencode')", RED, RESET);
    }

    println!("\n{}IP Rotator:{}", BOLD, RESET);
    match Command::new("ip-rotator").arg("status").output() {
        Ok(out) if out.status.success() => {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                println!("  {}", line);
            }
        }
        _ => println!("  {}daemon not running{}", YELLOW, RESET),
    }
}

fn cmd_net(args: &[String]) {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "status" => {
            for iface in list_net_interfaces() {
                println!(
                    "{:8} state={:7} mac={} ipv4={}",
                    iface.name,
                    iface.state,
                    iface.mac,
                    iface.ipv4.as_deref().unwrap_or("none")
                );
            }
            if let Ok(resolv) = fs::read_to_string("/etc/resolv.conf") {
                println!("DNS (/etc/resolv.conf):");
                for line in resolv.lines() {
                    println!("  {}", line);
                }
            }
        }
        "dhcp" => {
            let cfg = OsConfig::load_or_default(OS_CONF_PATH);
            let iface = args.get(1).map(|s| s.as_str()).unwrap_or(&cfg.interface);
            println!("Renewing DHCP lease on {}...", iface);
            let mut cmd = Command::new("udhcpc");
            cmd.args(["-i", iface, "-n", "-q", "-t", "5"]);
            if Path::new("/etc/rustcode/udhcpc.script").exists() {
                cmd.args(["-s", "/etc/rustcode/udhcpc.script"]);
            }
            let _ = cmd.status();
        }
        "dns" => {
            if let Some(ip) = args.get(1) {
                let content = format!("nameserver {}\nnameserver 8.8.8.8\n", ip);
                match fs::write("/etc/resolv.conf", content) {
                    Ok(()) => println!("Updated /etc/resolv.conf primary DNS to {}", ip),
                    Err(e) => eprintln!("Failed writing /etc/resolv.conf: {}", e),
                }
            } else {
                eprintln!("Usage: net dns <IP>");
            }
        }
        _ => eprintln!("Usage: net [status | dhcp [iface] | dns <IP>]"),
    }
}

fn cmd_opencode(args: &[String]) {
    let cfg = OsConfig::load_or_default(OS_CONF_PATH);
    if !Path::new(&cfg.opencode_bin).exists() {
        eprintln!(
            "{}OpenCode binary not found at {}.{}",
            RED, cfg.opencode_bin, RESET
        );
        eprintln!("Run 'fresh-install --reinstall-opencode' to restore/download OpenCode.");
        return;
    }

    let env_map = load_rotator_env();
    if let Some(proxy) = env_map.get("HTTP_PROXY").filter(|v| !v.is_empty()) {
        println!(
            "{}[RustCodeOS]{} Launching OpenCode via IP-rotator proxy ({})",
            CYAN, RESET, proxy
        );
    }

    let mut cmd = Command::new(&cfg.opencode_bin);
    cmd.args(args);
    apply_proxy_env(&mut cmd);

    match cmd.status() {
        Ok(st) if !st.success() => {
            eprintln!("opencode exited with status: {}", st);
        }
        Ok(_) => {}
        Err(e) => eprintln!("Failed to execute {}: {}", cfg.opencode_bin, e),
    }
}

fn run_external(program: &str, args: &[String]) {
    let mut cmd = Command::new(program);
    cmd.args(args);
    apply_proxy_env(&mut cmd);
    match cmd.status() {
        Ok(_) => {}
        Err(e) => eprintln!("{}: {}", program, e),
    }
}

fn execute_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return true;
    }

    let parts = split_args(trimmed);
    if parts.is_empty() {
        return true;
    }

    let cmd = parts[0].as_str();
    let args = &parts[1..];

    match cmd {
        "help" | "?" => print_help(),
        "exit" | "quit" => return false,
        "clear" => {
            print!("\x1b[2J\x1b[H");
            let _ = io::stdout().flush();
        }
        "cd" => {
            let target = args.first().map(|s| s.as_str()).unwrap_or("/root");
            if let Err(e) = env::set_current_dir(target) {
                eprintln!("cd: {}: {}", target, e);
            }
        }
        "export" => {
            for item in args {
                if let Some((k, v)) = item.split_once('=') {
                    env::set_var(k, v);
                } else {
                    eprintln!("export: expected KEY=VALUE, got '{}'", item);
                }
            }
        }
        "sysinfo" => cmd_sysinfo(),
        "net" => cmd_net(args),
        "opencode" => cmd_opencode(args),
        "rotate-ip" => run_external("ip-rotator", &["rotate".to_string()]),
        "ip" => {
            if args.is_empty() {
                run_external("ip-rotator", &["status".to_string()]);
            } else {
                run_external("ip-rotator", args);
            }
        }
        "install" => run_external("rustos-install", args),
        "fresh-install" => {
            let mut full_args = vec!["--factory-reset".to_string()];
            full_args.extend_from_slice(args);
            run_external("rustos-install", &full_args);
        }
        "reboot" => {
            if fs::write("/run/rustcode.action", "reboot").is_ok() {
                return false;
            }
            let _ = system_reboot();
        }
        "poweroff" | "shutdown" => {
            if fs::write("/run/rustcode.action", "poweroff").is_ok() {
                return false;
            }
            let _ = system_poweroff();
        }
        other => run_external(other, args),
    }

    true
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() >= 2 && args[0] == "-c" {
        let joined = args[1..].join(" ");
        for stmt in joined.split(';') {
            if !execute_line(stmt) {
                break;
            }
        }
        return;
    }

    println!(
        "{}Welcome to {} {}!{} Type '{}help{}' for commands, '{}opencode{}' to code, '{}rotate-ip{}' to rotate IP, or '{}install{}' / '{}fresh-install{}'.",
        BOLD, OS_NAME, OS_VERSION, RESET, CYAN, RESET, GREEN, RESET, YELLOW, RESET, CYAN, RESET, CYAN, RESET
    );

    let stdin = io::stdin();
    let mut handle = stdin.lock();
    let mut line = String::new();

    loop {
        let cwd = env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "/".into());
        print!("{}{}rustcode-os{}:{}{}# ", BOLD, GREEN, RESET, CYAN, cwd);
        print!("{}", RESET);
        let _ = io::stdout().flush();

        line.clear();
        match handle.read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {
                if !execute_line(&line) {
                    break;
                }
            }
            Err(e) => {
                eprintln!("read error: {}", e);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_args_quotes() {
        let a = split_args(r#"opencode --prompt "hello world" 'single arg'"#);
        assert_eq!(a, vec!["opencode", "--prompt", "hello world", "single arg"]);
    }
}
