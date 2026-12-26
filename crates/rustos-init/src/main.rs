use os_common::config::OsConfig;
use os_common::sys::{
    mount_fs, reap_zombies, read_kernel_version, send_signal, set_hostname, sync_filesystems,
    system_poweroff, system_reboot, MS_NODEV, MS_NOEXEC, MS_NOSUID, MS_RELATIME, SIGKILL, SIGTERM,
};
use os_common::ui::{log_fail, log_info, log_ok, log_warn, print_banner};
use os_common::{OS_CONF_PATH, OS_VERSION};
use std::env;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

fn mount_core_filesystems() {
    let mounts: &[(&str, &str, &str, u64, Option<&str>)] = &[
        ("proc", "/proc", "proc", MS_NOSUID | MS_NODEV | MS_NOEXEC | MS_RELATIME, None),
        ("sysfs", "/sys", "sysfs", MS_NOSUID | MS_NODEV | MS_NOEXEC | MS_RELATIME, None),
        ("devtmpfs", "/dev", "devtmpfs", MS_NOSUID | MS_RELATIME, Some("mode=0755")),
        ("devpts", "/dev/pts", "devpts", MS_NOSUID | MS_NOEXEC | MS_RELATIME, Some("gid=5,mode=620")),
        ("tmpfs", "/dev/shm", "tmpfs", MS_NOSUID | MS_NODEV, Some("mode=1777")),
        ("tmpfs", "/run", "tmpfs", MS_NOSUID | MS_NODEV, Some("mode=0755")),
        ("tmpfs", "/tmp", "tmpfs", MS_NOSUID | MS_NODEV, Some("mode=1777")),
    ];

    for (src, tgt, fstype, flags, opts) in mounts {
        match mount_fs(src, tgt, fstype, *flags, *opts) {
            Ok(()) => log_ok(&format!("Mounted {} on {} ({})", src, tgt, fstype)),
            Err(e) => log_warn(&format!("Mount {} -> {} skipped/failed: {}", src, tgt, e)),
        }
    }
}

fn setup_environment() {
    env::set_var(
        "PATH",
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    );
    env::set_var("HOME", "/root");
    env::set_var("USER", "root");
    env::set_var("TERM", "xterm-256color");
    env::set_var("LANG", "C.UTF-8");
    env::set_var("SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt");
    let _ = fs::create_dir_all("/root");
    let _ = fs::create_dir_all("/data");
    let _ = fs::create_dir_all("/var/log/rustcode");
    let _ = fs::create_dir_all("/etc/rustcode/wireguard");
}

fn load_kernel_modules() {
    let modules = [
        "virtio_pci",
        "virtio_blk",
        "virtio_net",
        "e1000",
        "ext4",
        "vfat",
        "tun",
        "wireguard",
    ];
    let has_modprobe = Path::new("/sbin/modprobe").exists() || Path::new("/bin/modprobe").exists();
    if !has_modprobe {
        return;
    }
    for m in modules {
        let _ = Command::new("modprobe")
            .arg("-q")
            .arg(m)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn read_cmdline() -> String {
    fs::read_to_string("/proc/cmdline").unwrap_or_default()
}

fn detect_primary_iface(preferred: &str) -> String {
    if Path::new(&format!("/sys/class/net/{}", preferred)).exists() {
        return preferred.to_string();
    }
    if let Ok(entries) = fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name != "lo" && !name.starts_with("wg") {
                return name;
            }
        }
    }
    preferred.to_string()
}

fn setup_networking(cfg: &OsConfig) {
    // Bring up loopback
    let _ = Command::new("ip").args(["link", "set", "lo", "up"]).status();
    let _ = Command::new("ip")
        .args(["addr", "add", "127.0.0.1/8", "dev", "lo"])
        .stderr(Stdio::null())
        .status();

    // Write fallback resolv.conf
    let resolv = format!(
        "nameserver {}\nnameserver {}\n",
        cfg.dns_primary, cfg.dns_secondary
    );
    let _ = fs::write("/etc/resolv.conf", resolv);

    let iface = detect_primary_iface(&cfg.interface);
    if !Path::new(&format!("/sys/class/net/{}", iface)).exists() {
        log_warn(&format!(
            "No network interface '{}' detected yet (offline/loopback only)",
            iface
        ));
        return;
    }

    let _ = Command::new("ip")
        .args(["link", "set", &iface, "up"])
        .status();
    log_ok(&format!("Network interface '{}' is UP", iface));

    if cfg.auto_dhcp {
        log_info(&format!("Requesting DHCP lease on {}...", iface));
        let script = "/etc/rustcode/udhcpc.script";
        let mut cmd = Command::new("udhcpc");
        cmd.args(["-i", &iface, "-n", "-q", "-t", "3", "-T", "2"]);
        if Path::new(script).exists() {
            cmd.args(["-s", script]);
        }
        match cmd.stdout(Stdio::null()).stderr(Stdio::null()).status() {
            Ok(st) if st.success() => log_ok(&format!("DHCP lease acquired on {}", iface)),
            Ok(_) => log_warn(&format!(
                "DHCP lease on {} did not succeed (continuing; run 'net dhcp' later)",
                iface
            )),
            Err(e) => log_warn(&format!("udhcpc unavailable: {}", e)),
        }
    }
}

fn mount_data_partition(cfg: &OsConfig) {
    // Try mounting persistent data partition if available by label, otherwise tmpfs
    let candidates = ["/dev/disk/by-label/RUSTCODE_DATA", "/dev/vda3", "/dev/sda3"];
    for dev in candidates {
        if Path::new(dev).exists() {
            if mount_fs(dev, &cfg.data_dir, "ext4", MS_RELATIME, None).is_ok() {
                log_ok(&format!("Mounted persistent data partition {} -> {}", dev, cfg.data_dir));
                return;
            }
        }
    }
    log_info(&format!(
        "Running in live/ephemeral mode; using RAM-backed {}",
        cfg.data_dir
    ));
}

fn start_ip_rotator() -> Option<Child> {
    let bin = if Path::new("/usr/sbin/ip-rotator").exists() {
        "/usr/sbin/ip-rotator"
    } else if Path::new("/usr/bin/ip-rotator").exists() {
        "/usr/bin/ip-rotator"
    } else {
        log_warn("ip-rotator binary not found; skipping daemon startup");
        return None;
    };

    match Command::new(bin)
        .arg("--daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            let pid = child.id();
            let _ = fs::write("/run/ip-rotator.pid", pid.to_string());
            log_ok(&format!("Started ip-rotator daemon (PID {})", pid));
            Some(child)
        }
        Err(e) => {
            log_fail(&format!("Failed to start ip-rotator daemon: {}", e));
            None
        }
    }
}

fn check_boot_fresh_reset(cmdline: &str) {
    if cmdline.contains("rustos.fresh=1") {
        log_warn("Kernel parameter rustos.fresh=1 detected! Running fresh factory reset...");
        let _ = Command::new("/usr/sbin/rustos-install")
            .args(["--factory-reset", "--yes", "--no-reboot"])
            .status();
    }
}

fn shutdown_sequence(rotator: &mut Option<Child>, do_reboot: bool) -> ! {
    log_info(if do_reboot {
        "Initiating RustCodeOS reboot..."
    } else {
        "Initiating RustCodeOS poweroff..."
    });

    if let Some(child) = rotator.as_mut() {
        let pid = child.id() as i32;
        let _ = send_signal(pid, SIGTERM);
        thread::sleep(Duration::from_millis(250));
        let _ = send_signal(pid, SIGKILL);
        let _ = child.wait();
    }

    reap_zombies();
    sync_filesystems();
    thread::sleep(Duration::from_millis(200));

    let res = if do_reboot {
        system_reboot()
    } else {
        system_poweroff()
    };

    if let Err(e) = res {
        log_fail(&format!("Kernel power syscall failed: {}", e));
    }
    loop {
        thread::sleep(Duration::from_secs(60));
    }
}

fn main() {
    let pid = std::process::id();
    if pid != 1 {
        eprintln!(
            "rustos-init: running as PID {} (expected PID 1 during OS boot).",
            pid
        );
        eprintln!("Pass --dry-run to inspect init configuration without mounting filesystems.");
        if env::args().any(|a| a == "--dry-run") {
            let cfg = OsConfig::load_or_default(OS_CONF_PATH);
            println!("Loaded OsConfig: {:#?}", cfg);
            return;
        }
    }

    // 1. Mount virtual filesystems
    mount_core_filesystems();
    setup_environment();

    // 2. Load config & hostname
    let cfg = OsConfig::load_or_default(OS_CONF_PATH);
    if let Err(e) = set_hostname(&cfg.hostname) {
        log_warn(&format!("Could not set hostname '{}': {}", cfg.hostname, e));
    } else {
        log_ok(&format!("Hostname set to '{}'", cfg.hostname));
    }

    let kernel = read_kernel_version();
    print_banner(OS_VERSION, &kernel);

    // 3. Hardware/drivers, storage, boot flags
    load_kernel_modules();
    mount_data_partition(&cfg);
    let cmdline = read_cmdline();
    check_boot_fresh_reset(&cmdline);

    // 4. Networking
    setup_networking(&cfg);

    // 5. Start modular IP rotator daemon
    let mut rotator_child = if cfg.auto_start_rotator {
        start_ip_rotator()
    } else {
        None
    };

    // Give daemon a brief moment to bind sockets and create /run/ip-rotator.env
    thread::sleep(Duration::from_millis(150));

    // 6. Supervise main Rust OS shell loop
    let shell_bin = if Path::new("/usr/bin/rustos-shell").exists() {
        "/usr/bin/rustos-shell"
    } else {
        "/bin/sh"
    };

    log_ok("RustCodeOS boot complete. Launching rustos-shell...");
    println!();

    loop {
        reap_zombies();

        // Ensure ip-rotator stays alive if enabled
        if cfg.auto_start_rotator {
            if let Some(child) = rotator_child.as_mut() {
                if let Ok(Some(_)) = child.try_wait() {
                    log_warn("ip-rotator exited unexpectedly; restarting...");
                    rotator_child = start_ip_rotator();
                }
            }
        }

        let status = Command::new(shell_bin).status();
        reap_zombies();

        // Check if shell requested reboot or poweroff
        if let Ok(action) = fs::read_to_string("/run/rustcode.action") {
            let _ = fs::remove_file("/run/rustcode.action");
            match action.trim() {
                "reboot" => shutdown_sequence(&mut rotator_child, true),
                "poweroff" => shutdown_sequence(&mut rotator_child, false),
                _ => {}
            }
        }

        match status {
            Ok(st) => {
                log_warn(&format!(
                    "Primary shell exited ({}). Respawning in 1s...",
                    st
                ));
            }
            Err(e) => {
                log_fail(&format!("Failed to launch {}: {}. Falling back to /bin/sh", shell_bin, e));
                let _ = Command::new("/bin/sh").status();
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}
