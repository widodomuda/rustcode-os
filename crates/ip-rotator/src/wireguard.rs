use os_common::net::random_u64;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn list_wireguard_profiles(dir: &str) -> Vec<PathBuf> {
    let mut profiles = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("conf") {
                profiles.push(path);
            }
        }
    }
    profiles.sort();
    profiles
}

fn extract_endpoint(conf_path: &Path) -> Option<String> {
    let text = fs::read_to_string(conf_path).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("Endpoint") {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

pub fn rotate_wireguard(
    dir: &str,
    iface: &str,
    strategy: &str,
    current_index: &mut usize,
) -> io::Result<String> {
    let profiles = list_wireguard_profiles(dir);
    if profiles.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "No WireGuard .conf profiles found in {} (place .conf files there first)",
                dir
            ),
        ));
    }

    let next_idx = if strategy == "random" && profiles.len() > 1 {
        let mut idx = (random_u64() as usize) % profiles.len();
        if idx == *current_index {
            idx = (idx + 1) % profiles.len();
        }
        idx
    } else {
        (*current_index + 1) % profiles.len()
    };
    *current_index = next_idx;
    let selected = &profiles[next_idx];

    // Tear down existing interface cleanly
    let _ = Command::new("wg-quick").args(["down", iface]).output();
    let _ = Command::new("ip")
        .args(["link", "delete", "dev", iface])
        .output();

    // Bring up selected profile
    let out = Command::new("wg-quick")
        .arg("up")
        .arg(selected)
        .output()
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("Failed to execute wg-quick (install wireguard-tools): {}", e),
            )
        })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("wg-quick up {:?} failed: {}", selected, stderr.trim()),
        ));
    }

    let endpoint = extract_endpoint(selected).unwrap_or_else(|| "unknown".into());
    let name = selected
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| selected.display().to_string());
    Ok(format!(
        "WireGuard rotated to profile '{}' (endpoint: {})",
        name, endpoint
    ))
}
