pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";
pub const RED: &str = "\x1b[31m";
pub const GREEN: &str = "\x1b[32m";
pub const YELLOW: &str = "\x1b[33m";
pub const BLUE: &str = "\x1b[34m";
pub const CYAN: &str = "\x1b[36m";

pub fn log_ok(msg: &str) {
    println!("[{}{}  OK  {}] {}", BOLD, GREEN, RESET, msg);
}

pub fn log_info(msg: &str) {
    println!("[{}{} INFO {}] {}", BOLD, CYAN, RESET, msg);
}

pub fn log_warn(msg: &str) {
    println!("[{}{} WARN {}] {}", BOLD, YELLOW, RESET, msg);
}

pub fn log_fail(msg: &str) {
    eprintln!("[{}{} FAIL {}] {}", BOLD, RED, RESET, msg);
}

pub fn print_banner(version: &str, kernel: &str) {
    println!(
        "{}{}
  ____            _    ____          _       ___  ____  
 |  _ \\ _   _ ___| |_ / ___|___   __| | ___ / _ \\/ ___| 
 | |_) | | | / __| __| |   / _ \\ / _` |/ _ \\ | | \\___ \\ 
 |  _ <| |_| \\__ \\ |_| |__| (_) | (_| |  __/ |_| |___) |
 |_| \\_\\\\__,_|___/\\__|\\____\\___/ \\__,_|\\___|\\___/|____/ 
{}  Minimal Rust-Userspace OS for OpenCode + Modular IP Rotation
  Version: {} | Kernel: {}
{}",
        BOLD, CYAN, RESET, version, kernel, RESET
    );
}
