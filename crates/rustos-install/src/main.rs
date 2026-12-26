use os_common::config::{OsConfig, RotatorConfig};
use os_common::sys::{
    mount_fs, read_pid_file, send_signal, sync_filesystems, umount_fs, MS_RELATIME, SIGKILL,
    SIGTERM,
};
use os_common::ui::{log_fail, log_info, log_ok, log_warn, BOLD, CYAN, GREEN, RED, RESET, YELLOW};
use os_common::{
    CONFIG_DIR, OS_CONF_PATH, OS_NAME, OS_VERSION, PRISTINE_DIR, PROXIES_LIST_PATH,
    ROTATOR_CONF_PATH,
};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
struct BlockDevice {
    name: String,
    path: String,
    size_mb: u64,
    model: String,
}

fn discover_disks() -> Vec<BlockDevice> {
    let mut disks = Vec::new();
    let entries = match fs::read_dir("/sys/block") {
        Ok(e) => e,
        Err(_) => return disks,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("sr")
            || name.starts_with("dm-")
            || name.starts_with("zram")
        {
            continue;
        }
        let base = entry.path();
        let sectors: u64 = fs::read_to_string(base.join("size"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let size_mb = (sectors * 512) / (1024 * 1024);
        if size_mb == 0 {
            continue;
        }
        let model = fs::read_to_string(base.join("device/model"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "Virtual/Block Disk".into());
        disks.push(BlockDevice {
            path: format!("/dev/{}", name),
            name,
            size_mb,
            model,
        });
    }
    disks.sort_by(|a, b| a.name.cmp(&b.name));
    disks
}

fn part_path(disk: &str, num: u8) -> String {
    if disk.contains("nvme") || disk.contains("mmcblk") || disk.contains("loop") {
        format!("{}p{}", disk, num)
    } else {
        format!("{}{}", disk, num)
    }
}

fn confirm(prompt: &str) -> bool {
    print!("{} [yes/N]: ", prompt);
    let _ = io::stdout().flush();
    let mut input = String::new();
    if io::stdin().read_line(&mut input).is_ok() {
        matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    } else {
        false
    }
}

fn run_checked(program: &str, args: &[&str]) -> io::Result<()> {
    let out = Command::new(program).args(args).output()?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "{} {:?} failed (exit {:?}): {} {}",
                program,
                args,
                out.status.code(),
                stdout.trim(),
                stderr.trim()
            ),
        ))
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    if !src.exists() {
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&src_path)?;
        if meta.file_type().is_symlink() {
            let link_target = fs::read_link(&src_path)?;
            let _ = fs::remove_file(&dst_path);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link_target, &dst_path)?;
        } else if meta.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if meta.is_file() {
            fs::copy(&src_path, &dst_path)?;
            let _ = fs::set_permissions(&dst_path, meta.permissions());
        }
    }
    Ok(())
}

fn wipe_directory_contents(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

fn zero_disk_header(disk: &str) -> io::Result<()> {
    let mut f = OpenOptions::new().write(true).open(disk)?;
    let zeros = vec![0u8; 1024 * 1024]; // 1 MiB header wipe
    f.write_all(&zeros)?;
    f.sync_all()?;
    Ok(())
}

fn partition_disk(disk: &str) -> io::Result<()> {
    log_info(&format!("Wiping existing partition table on {}...", disk));
    zero_disk_header(disk)?;

    if Command::new("parted").arg("--version").output().is_ok() {
        log_info("Creating fresh GPT partition layout with parted...");
        run_checked("parted", &["-s", disk, "mklabel", "gpt"])?;
        run_checked("parted", &["-s", disk, "mkpart", "ESP", "fat32", "1MiB", "129MiB"])?;
        run_checked("parted", &["-s", disk, "set", "1", "esp", "on"])?;
        run_checked("parted", &["-s", disk, "set", "1", "boot", "on"])?;
        run_checked("parted", &["-s", disk, "mkpart", "RUSTCODE_ROOT", "ext4", "129MiB", "60%"])?;
        run_checked("parted", &["-s", disk, "mkpart", "RUSTCODE_DATA", "ext4", "60%", "100%"])?;
    } else if Command::new("fdisk").arg("-v").output().is_ok() {
        log_info("Creating fresh MBR partition layout with fdisk...");
        let script = "o\nn\np\n1\n2048\n+128M\nt\nc\na\nn\np\n2\n\n+512M\nn\np\n3\n\n\nw\n";
        let mut child = Command::new("fdisk")
            .arg(disk)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(script.as_bytes());
        }
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::new(io::ErrorKind::Other, "fdisk partitioning failed"));
        }
    } else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Neither 'parted' nor 'fdisk' is available to partition the disk",
        ));
    }

    // Wait for kernel to register new partition nodes
    let _ = Command::new("mdev").arg("-s").status();
    let _ = Command::new("partprobe").arg(disk).status();
    for _ in 0..20 {
        if Path::new(&part_path(disk, 3)).exists() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn install_to_disk(disk: &str, auto: bool) -> io::Result<()> {
    println!(
        "{}{}=== {} {} Fresh Disk Installer ==={}",
        BOLD, CYAN, OS_NAME, OS_VERSION, RESET
    );

    if !Path::new(disk).exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Target disk '{}' does not exist", disk),
        ));
    }

    if !auto {
        println!(
            "{}WARNING: ALL DATA ON {} WILL BE PERMANENTLY ERASED!{}",
            RED, disk, RESET
        );
        if !confirm(&format!("Proceed with fresh install onto {}", disk)) {
            println!("Installation aborted.");
            return Ok(());
        }
    }

    // 1. Partition disk from scratch
    partition_disk(disk)?;
    let p_boot = part_path(disk, 1);
    let p_root = part_path(disk, 2);
    let p_data = part_path(disk, 3);
    log_ok(&format!(
        "Partitioned {}: boot={}, root={}, data={}",
        disk, p_boot, p_root, p_data
    ));

    // 2. Format filesystems
    log_info("Formatting partitions...");
    if Command::new("mkfs.vfat").arg("--help").output().is_ok() {
        run_checked("mkfs.vfat", &["-F", "32", "-n", "RUSTBOOT", &p_boot])?;
    } else {
        log_warn("mkfs.vfat not found; formatting boot partition as ext4 fallback");
        run_checked("mkfs.ext4", &["-F", "-L", "RUSTBOOT", &p_boot])?;
    }
    run_checked("mkfs.ext4", &["-F", "-L", "RUSTCODE_ROOT", &p_root])?;
    run_checked("mkfs.ext4", &["-F", "-L", "RUSTCODE_DATA", &p_data])?;
    log_ok("All partitions formatted cleanly");

    // 3. Mount target partitions
    let mnt = PathBuf::from("/mnt/rustcode-install");
    let mnt_boot = mnt.join("boot");
    let mnt_data = mnt.join("data");
    fs::create_dir_all(&mnt)?;

    mount_fs(&p_root, &mnt.to_string_lossy(), "ext4", MS_RELATIME, None)?;
    fs::create_dir_all(&mnt_boot)?;
    fs::create_dir_all(&mnt_data)?;

    let boot_fstype = if Command::new("mkfs.vfat").arg("--help").output().is_ok() {
        "vfat"
    } else {
        "ext4"
    };
    let _ = mount_fs(&p_boot, &mnt_boot.to_string_lossy(), boot_fstype, MS_RELATIME, None);
    let _ = mount_fs(&p_data, &mnt_data.to_string_lossy(), "ext4", MS_RELATIME, None);

    // 4. Create base directory hierarchy on target root
    for dir in [
        "bin", "sbin", "usr", "etc", "lib", "lib64", "opt", "proc", "sys", "dev", "run", "tmp",
        "root", "var/log/rustcode",
    ] {
        fs::create_dir_all(mnt.join(dir))?;
    }

    // 5. Copy OS userspace + Rust binaries + OpenCode cleanly
    log_info("Installing RustCodeOS userspace & OpenCode to target root...");
    for src_dir in ["/bin", "/sbin", "/usr", "/lib", "/etc/rustcode", "/etc/ssl", "/opt/rustcode"] {
        let src = Path::new(src_dir);
        if src.exists() {
            let rel = src_dir.trim_start_matches('/');
            copy_dir_recursive(src, &mnt.join(rel))?;
        }
    }
    if Path::new("/init").exists() {
        let _ = fs::copy("/init", mnt.join("init"));
    }

    // 6. Copy kernel & initramfs if available in live environment
    let mut boot_files_copied = false;
    for boot_src in ["/boot", "/opt/rustcode/boot"] {
        let bp = Path::new(boot_src);
        if bp.join("vmlinuz").exists() {
            let _ = fs::copy(bp.join("vmlinuz"), mnt_boot.join("vmlinuz"));
            boot_files_copied = true;
        }
        if bp.join("initramfs.cpio.gz").exists() {
            let _ = fs::copy(
                bp.join("initramfs.cpio.gz"),
                mnt_boot.join("initramfs.cpio.gz"),
            );
        }
    }

    // 7. Write GRUB boot configuration (Normal + Fresh Factory Reset boot entry)
    let grub_dir = mnt_boot.join("grub");
    fs::create_dir_all(&grub_dir)?;
    let grub_cfg = "\
set timeout=3
set default=0

menuentry \"RustCodeOS (OpenCode + IP Rotator)\" {
    linux /vmlinuz console=tty0 console=ttyS0,115200 root=LABEL=RUSTCODE_ROOT rw quiet
    initrd /initramfs.cpio.gz
}

menuentry \"RustCodeOS (Fresh Factory Reset from Scratch)\" {
    linux /vmlinuz console=tty0 console=ttyS0,115200 root=LABEL=RUSTCODE_ROOT rw rustos.fresh=1
    initrd /initramfs.cpio.gz
}
";
    fs::write(grub_dir.join("grub.cfg"), grub_cfg)?;

    // Install GRUB bootloader if grub-install is available
    if Command::new("grub-install").arg("--version").output().is_ok() {
        let _ = Command::new("grub-install")
            .args([
                "--target=i386-pc",
                &format!("--boot-directory={}", mnt_boot.display()),
                disk,
            ])
            .status();
    }

    // 8. Write install metadata
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let meta = format!(
        "os = {}\nversion = {}\ninstalled_at_unix = {}\ndisk = {}\nboot_part = {}\nroot_part = {}\ndata_part = {}\nboot_kernel_bundled = {}\n",
        OS_NAME, OS_VERSION, ts, disk, p_boot, p_root, p_data, boot_files_copied
    );
    fs::create_dir_all(mnt.join("etc/rustcode"))?;
    fs::write(mnt.join("etc/rustcode/install.meta"), meta)?;

    // 9. Sync and unmount cleanly
    sync_filesystems();
    let _ = umount_fs(&mnt_data.to_string_lossy(), true);
    let _ = umount_fs(&mnt_boot.to_string_lossy(), true);
    let _ = umount_fs(&mnt.to_string_lossy(), true);

    log_ok(&format!(
        "Fresh install of {} {} onto {} complete!",
        OS_NAME, OS_VERSION, disk
    ));
    Ok(())
}

fn restore_pristine_configs() -> io::Result<()> {
    fs::create_dir_all(CONFIG_DIR)?;
    fs::create_dir_all(format!("{}/wireguard", CONFIG_DIR))?;

    let pristine_etc = Path::new(PRISTINE_DIR).join("etc");
    if pristine_etc.exists() {
        copy_dir_recursive(&pristine_etc, Path::new(CONFIG_DIR))?;
        log_ok("Restored pristine OS configs from /opt/rustcode/pristine/etc");
    } else {
        OsConfig::default()
            .to_kv()
            .save(OS_CONF_PATH, "RustCodeOS System Configuration (Factory Default)")?;
        RotatorConfig::default()
            .to_kv()
            .save(ROTATOR_CONF_PATH, "RustCodeOS Modular IP Rotator (Factory Default)")?;
        fs::write(
            PROXIES_LIST_PATH,
            "# Upstream proxy list (Factory Default)\n",
        )?;
        log_ok("Regenerated factory-default OS & IP rotator configs");
    }
    Ok(())
}

fn restore_or_download_opencode(force_download: bool) -> io::Result<()> {
    let cfg = OsConfig::load_or_default(OS_CONF_PATH);
    let target_bin = Path::new(&cfg.opencode_bin);
    if let Some(parent) = target_bin.parent() {
        fs::create_dir_all(parent)?;
    }

    let pristine_archive = Path::new(PRISTINE_DIR).join("opencode.tar.gz");

    if force_download || (!target_bin.exists() && !pristine_archive.exists()) {
        log_info(&format!(
            "Downloading fresh OpenCode release from github.com/{}...",
            cfg.opencode_repo
        ));
        let url = format!(
            "https://github.com/{}/releases/latest/download/opencode-linux-x64-baseline.tar.gz",
            cfg.opencode_repo
        );
        let tmp_tar = "/tmp/opencode-fresh.tar.gz";
        let dl_ok = if Command::new("curl").arg("--version").output().is_ok() {
            Command::new("curl")
                .args(["-fsSL", "-o", tmp_tar, &url])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        } else {
            Command::new("wget")
                .args(["-q", "-O", tmp_tar, &url])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };

        if dl_ok && Path::new(tmp_tar).exists() {
            let _ = Command::new("tar")
                .args(["-xzf", tmp_tar, "-C", "/usr/local/bin"])
                .status();
            let _ = fs::remove_file(tmp_tar);
            log_ok("Downloaded and installed fresh OpenCode binary from GitHub");
            return Ok(());
        } else {
            log_warn("Online download unavailable; checking local pristine binary");
        }
    }

    if pristine_archive.exists() {
        let status = Command::new("tar")
            .args([
                "-xzf",
                &pristine_archive.to_string_lossy(),
                "-C",
                "/usr/local/bin",
            ])
            .status()?;
        if status.success() {
            log_ok("Restored pristine OpenCode binary from /opt/rustcode/pristine/opencode.tar.gz");
            return Ok(());
        }
    }

    if target_bin.exists() {
        log_ok("Verified intact OpenCode binary in /usr/local/bin/opencode");
        Ok(())
    } else {
        log_warn("OpenCode binary not found (run with --reinstall-opencode when online)");
        Ok(())
    }
}

fn factory_reset(reinstall_opencode: bool, yes: bool, no_reboot: bool) -> io::Result<()> {
    println!(
        "{}{}=== {} {} Factory Reset / Fresh Reinstall from Scratch ==={}",
        BOLD, YELLOW, OS_NAME, OS_VERSION, RESET
    );

    if !yes {
        println!("This will wipe /data, /root, OpenCode caches/configs, WireGuard profiles, and proxy lists,");
        println!("then restore pristine RustCodeOS defaults and OpenCode from scratch.");
        if !confirm("Proceed with factory reset") {
            println!("Factory reset cancelled.");
            return Ok(());
        }
    }

    // 1. Stop ip-rotator daemon if running
    if let Some(pid) = read_pid_file("/run/ip-rotator.pid") {
        log_info(&format!("Stopping ip-rotator daemon (PID {})...", pid));
        let _ = send_signal(pid, SIGTERM);
        thread::sleep(Duration::from_millis(200));
        let _ = send_signal(pid, SIGKILL);
    }

    // 2. Wipe runtime & user state
    log_info("Wiping user data, OpenCode state, logs, and temporary files...");
    for dir in [
        "/data",
        "/root",
        "/var/log/rustcode",
        "/etc/rustcode/wireguard",
    ] {
        wipe_directory_contents(Path::new(dir));
    }
    let _ = fs::remove_file("/run/ip-rotator.sock");
    let _ = fs::remove_file("/run/ip-rotator.env");
    log_ok("All mutable OS & OpenCode state wiped cleanly");

    // 3. Restore pristine configs
    restore_pristine_configs()?;

    // 4. Restore / re-download OpenCode
    restore_or_download_opencode(reinstall_opencode)?;

    // 5. Restart ip-rotator daemon cleanly
    if Path::new("/usr/sbin/ip-rotator").exists() {
        if let Ok(child) = Command::new("/usr/sbin/ip-rotator")
            .arg("--daemon")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            let _ = fs::write("/run/ip-rotator.pid", child.id().to_string());
            log_ok(&format!(
                "Restarted clean ip-rotator daemon (PID {})",
                child.id()
            ));
        }
    }

    sync_filesystems();
    log_ok(&format!(
        "{}Factory reset complete! System is back to a brand-new state.{}",
        GREEN, RESET
    ));

    if !no_reboot && Path::new("/run").exists() && confirm("Reboot into fresh system now?") {
        let _ = fs::write("/run/rustcode.action", "reboot");
    }

    Ok(())
}

fn print_usage() {
    println!(
        "RustCodeOS Installer & Fresh Reinstall Tool\n\
         \n\
         Usage:\n\
         \trustos-install --list-disks                         List available block devices\n\
         \trustos-install --disk /dev/vda [--auto]             Fresh install OS + OpenCode to disk from scratch\n\
         \trustos-install --factory-reset [--yes] [--no-reboot] [--reinstall-opencode]\n\
         \t                                                    Wipe state & fresh reinstall OS + OpenCode"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        println!("\nDetected disks:");
        let disks = discover_disks();
        if disks.is_empty() {
            println!("  (no writable block disks detected)");
        } else {
            for d in disks {
                println!("  - {} ({} MiB) [{}]", d.path, d.size_mb, d.model);
            }
        }
        return;
    }

    if args.iter().any(|a| a == "--list-disks") {
        let disks = discover_disks();
        if disks.is_empty() {
            println!("No block disks found.");
        } else {
            for d in disks {
                println!("{}  {:>6} MiB  {}", d.path, d.size_mb, d.model);
            }
        }
        return;
    }

    let auto = args.iter().any(|a| a == "--auto" || a == "--yes" || a == "-y");
    let no_reboot = args.iter().any(|a| a == "--no-reboot");
    let reinstall_opencode = args.iter().any(|a| a == "--reinstall-opencode");

    if args.iter().any(|a| a == "--factory-reset") {
        if let Err(e) = factory_reset(reinstall_opencode, auto, no_reboot) {
            log_fail(&format!("Factory reset failed: {}", e));
            std::process::exit(1);
        }
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--disk") {
        if let Some(disk) = args.get(pos + 1) {
            if let Err(e) = install_to_disk(disk, auto) {
                log_fail(&format!("Disk installation failed: {}", e));
                std::process::exit(1);
            }
            return;
        }
    }

    print_usage();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_part_path_naming() {
        assert_eq!(part_path("/dev/vda", 1), "/dev/vda1");
        assert_eq!(part_path("/dev/sda", 3), "/dev/sda3");
        assert_eq!(part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
    }
}
