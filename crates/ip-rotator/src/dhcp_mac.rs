use os_common::net::{generate_random_mac, get_iface_ipv4};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

/// Randomizes the MAC address of the given network interface and requests
/// a fresh DHCP lease to rotate the assigned local/LAN IP address.
pub fn rotate_dhcp_mac(iface: &str) -> io::Result<String> {
    let sys_path = format!("/sys/class/net/{}", iface);
    if !Path::new(&sys_path).exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Network interface '{}' does not exist", iface),
        ));
    }

    let old_mac = fs::read_to_string(format!("{}/address", sys_path))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".into());
    let old_ip = get_iface_ipv4(iface).unwrap_or_else(|| "none".into());
    let new_mac = generate_random_mac();

    let down = Command::new("ip")
        .args(["link", "set", "dev", iface, "down"])
        .output()?;
    if !down.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "ip link set {} down failed: {}",
                iface,
                String::from_utf8_lossy(&down.stderr).trim()
            ),
        ));
    }

    let set_mac = Command::new("ip")
        .args(["link", "set", "dev", iface, "address", &new_mac])
        .output()?;
    if !set_mac.status.success() {
        let _ = Command::new("ip")
            .args(["link", "set", "dev", iface, "up"])
            .output();
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "Failed to set MAC {} on {}: {}",
                new_mac,
                iface,
                String::from_utf8_lossy(&set_mac.stderr).trim()
            ),
        ));
    }

    let _ = Command::new("ip")
        .args(["addr", "flush", "dev", iface])
        .output();
    let _ = Command::new("ip")
        .args(["link", "set", "dev", iface, "up"])
        .output();

    // Renew DHCP lease via udhcpc (BusyBox)
    let mut dhcp_cmd = Command::new("udhcpc");
    dhcp_cmd.args(["-i", iface, "-n", "-q", "-t", "3", "-T", "2"]);
    if Path::new("/etc/rustcode/udhcpc.script").exists() {
        dhcp_cmd.args(["-s", "/etc/rustcode/udhcpc.script"]);
    }
    let dhcp_ok = dhcp_cmd
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let new_ip = get_iface_ipv4(iface).unwrap_or_else(|| "pending".into());
    Ok(format!(
        "Interface {} rotated: MAC {} -> {}, IP {} -> {} (dhcp={})",
        iface,
        old_mac,
        new_mac,
        old_ip,
        new_ip,
        if dhcp_ok { "ok" } else { "skipped/failed" }
    ))
}
