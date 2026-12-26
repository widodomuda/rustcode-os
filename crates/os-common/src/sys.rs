use std::ffi::CString;
use std::fs;
use std::io;
use std::path::Path;
use std::ptr;

pub const MS_RDONLY: u64 = 1;
pub const MS_NOSUID: u64 = 2;
pub const MS_NODEV: u64 = 4;
pub const MS_NOEXEC: u64 = 8;
pub const MS_REMOUNT: u64 = 32;
pub const MS_RELATIME: u64 = 1 << 21;

pub const MNT_DETACH: i32 = 2;

pub const LINUX_REBOOT_CMD_RESTART: i32 = 0x0123_4567;
pub const LINUX_REBOOT_CMD_POWER_OFF: i32 = 0x4321_fedc_u32 as i32;

pub const WNOHANG: i32 = 1;
pub const SIGTERM: i32 = 15;
pub const SIGKILL: i32 = 9;

extern "C" {
    fn mount(
        source: *const i8,
        target: *const i8,
        filesystemtype: *const i8,
        mountflags: u64,
        data: *const i8,
    ) -> i32;
    fn umount2(target: *const i8, flags: i32) -> i32;
    fn reboot(cmd: i32) -> i32;
    fn sethostname(name: *const i8, len: usize) -> i32;
    fn sync();
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn setsid() -> i32;
    fn geteuid() -> u32;
    fn kill(pid: i32, sig: i32) -> i32;
}

pub fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

pub fn create_session() -> io::Result<i32> {
    let r = unsafe { setsid() };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

pub fn mount_fs(
    source: &str,
    target: &str,
    fstype: &str,
    flags: u64,
    data: Option<&str>,
) -> io::Result<()> {
    fs::create_dir_all(target)?;
    let c_src = CString::new(source).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let c_tgt = CString::new(target).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let c_fst = CString::new(fstype).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let c_dat = match data {
        Some(d) => Some(
            CString::new(d).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?,
        ),
        None => None,
    };

    let ret = unsafe {
        mount(
            c_src.as_ptr(),
            c_tgt.as_ptr(),
            c_fst.as_ptr(),
            flags,
            c_dat.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
        )
    };
    if ret == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        // EBUSY (16) usually means already mounted (e.g. devtmpfs mounted by kernel)
        if err.raw_os_error() == Some(16) {
            Ok(())
        } else {
            Err(err)
        }
    }
}

pub fn umount_fs(target: &str, detach: bool) -> io::Result<()> {
    let c_tgt = CString::new(target).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let flags = if detach { MNT_DETACH } else { 0 };
    let ret = unsafe { umount2(c_tgt.as_ptr(), flags) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn set_hostname(name: &str) -> io::Result<()> {
    let ret = unsafe { sethostname(name.as_ptr() as *const i8, name.len()) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn sync_filesystems() {
    unsafe { sync() };
}

pub fn send_signal(pid: i32, sig: i32) -> io::Result<()> {
    let ret = unsafe { kill(pid, sig) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Reap any terminated child processes without blocking. Returns number reaped.
pub fn reap_zombies() -> usize {
    let mut reaped = 0;
    let mut status: i32 = 0;
    loop {
        let pid = unsafe { waitpid(-1, &mut status as *mut i32, WNOHANG) };
        if pid > 0 {
            reaped += 1;
        } else {
            break;
        }
    }
    reaped
}

pub fn system_reboot() -> io::Result<()> {
    sync_filesystems();
    let ret = unsafe { reboot(LINUX_REBOOT_CMD_RESTART) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn system_poweroff() -> io::Result<()> {
    sync_filesystems();
    let ret = unsafe { reboot(LINUX_REBOOT_CMD_POWER_OFF) };
    if ret == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn read_kernel_version() -> String {
    fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string())
}

pub fn read_uptime_secs() -> f64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, Default)]
pub struct MemInfo {
    pub total_mb: u64,
    pub available_mb: u64,
    pub used_mb: u64,
}

pub fn read_meminfo() -> MemInfo {
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    if let Ok(text) = fs::read_to_string("/proc/meminfo") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            }
        }
    }
    let used_kb = total_kb.saturating_sub(avail_kb);
    MemInfo {
        total_mb: total_kb / 1024,
        available_mb: avail_kb / 1024,
        used_mb: used_kb / 1024,
    }
}

pub fn is_mounted(target: &str) -> bool {
    if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let _dev = parts.next();
            if let Some(mnt) = parts.next() {
                if mnt == target {
                    return true;
                }
            }
        }
    }
    false
}

pub fn read_pid_file<P: AsRef<Path>>(path: P) -> Option<i32> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
}
