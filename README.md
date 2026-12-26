# RustCodeOS — Minimal Rust-Based OS untuk OpenCode + Modular IP Rotation + Fresh Install

**RustCodeOS** adalah sistem operasi minimal berbasis **Linux Kernel + 100% Rust Userspace** (PID 1 init, interactive shell, modular IP rotator daemon, dan disk installer / factory reset ditulis dengan Rust static musl binary) yang dirancang khusus agar bisa:

1. **Menjalankan binary asli `opencode`** secara native di dalam OS (dengan dukungan PTY, TLS CA certificates, dan routing proxy otomatis).
2. **Rotate IP Address secara modular** lewat satu daemon Rust (`ip-rotator`) yang mendukung:
   - **Proxy Pool** (`proxy_pool`): local multithreaded HTTP/CONNECT proxy di `127.0.0.1:8118` yang merotasi upstream proxy **HTTP & SOCKS5** (round-robin / random) secara otomatis maupun manual.
   - **Tor** (`tor`): rotasi circuit exit IP lewat **Tor ControlPort `SIGNAL NEWNYM`** dan routing via SOCKS5.
   - **WireGuard** (`wireguard`): rotasi otomatis antar file profil `.conf` di `/etc/rustcode/wireguard/`.
   - **DHCP / MAC Spoofing** (`dhcp_mac`): randomisasi MAC address (locally-administered unicast) + renew DHCP lease.
   - **Direct** (`direct`): koneksi langsung tanpa proxy.
3. **Fresh Install from Scratch**:
   - **Build pipeline dari nol** (`./scripts/build-all.sh`): compile seluruh userspace Rust (static `x86_64-unknown-linux-musl`), unduh Linux kernel + binary `opencode`, rakit rootfs + `initramfs.cpio.gz`, dan buat bootable hybrid BIOS/UEFI ISO (`dist/rustcode-os.iso`).
   - **In-OS Disk Installer** (`rustos-install --disk /dev/vda`): partisi disk target dari nol (GPT: `ESP/Boot` + `RUSTCODE_ROOT` + `RUSTCODE_DATA`), format FAT32/ext4, salin OS + `opencode`, dan buat konfigurasi GRUB (termasuk boot entry *Fresh Factory Reset*).
   - **Factory Reset / Fresh Reinstall** (`fresh-install` / `rustos-install --factory-reset`): hapus bersih seluruh state OS, data, cache/konfigurasi OpenCode, daftar proxy, lalu pulihkan OS + OpenCode ke kondisi baru dari nol (offline dari arsip pristine maupun online via `--reinstall-opencode`).

---

## Arsitektur Proyek

```text
rustcode-os/
├── Cargo.toml                  # Rust workspace (zero external crate deps, static musl!)
├── Makefile                    # Target build/test/iso/qemu
├── config/                     # Default config OS, IP rotator, proxies.list, udhcpc.script
├── crates/
│   ├── os-common/              # Shared library: Linux syscall FFI, config parser, net/MAC/HTTP helpers, ANSI UI
│   ├── rustos-init/            # PID 1 Init System (mount /proc,/sys,/dev,/dev/pts,/run,/tmp, DHCP, daemon supervisor)
│   ├── ip-rotator/             # Modular IP Rotator Daemon (HTTP/CONNECT & SOCKS5 router, Tor NEWNYM, WireGuard, DHCP/MAC)
│   ├── rustos-shell/           # Interactive OS Shell & OpenCode launcher (auto-inject HTTP_PROXY/HTTPS_PROXY)
│   └── rustos-install/         # Fresh Disk Installer (GPT/ext4/GRUB) & Factory Reset / Reinstall tool
└── scripts/
    ├── build-all.sh            # Master build-from-scratch pipeline
    ├── fetch-kernel.sh         # Unduh Linux x86_64 vmlinuz (atau compile kernel dari source: --from-source)
    ├── fetch-opencode.sh       # Unduh binary asli opencode-linux-x64-baseline-musl
    ├── build-rootfs.sh         # Compile static Rust musl + rakit rootfs & initramfs.cpio.gz
    ├── build-iso.sh            # Bangun bootable BIOS+UEFI ISO (dist/rustcode-os.iso)
    └── run-qemu.sh             # Jalankan OS di QEMU (direct boot, ISO boot, atau dengan virtual disk kosong)
```

---

## Cara Build dari Nol (Fresh Build from Scratch)

```bash
cd rustcode-os

# 1. Jalankan unit & integration tests Rust
make test

# 2. Build seluruh OS dari nol (kernel + opencode + static Rust rootfs + bootable ISO)
./scripts/build-all.sh
# (Opsional: compile Linux kernel langsung dari source kernel.org)
# ./scripts/build-all.sh --from-source
```

Output build berada di `dist/`:
- `dist/vmlinuz` — Linux x86_64 kernel
- `dist/initramfs.cpio.gz` — Rootfs minimal berbasis Rust + OpenCode
- `dist/rustcode-os.iso` — Bootable hybrid BIOS+UEFI ISO image

---

## Cara Menjalankan di QEMU

```bash
# Boot cepat (direct kernel + initramfs)
./scripts/run-qemu.sh

# Boot dari ISO image (GRUB menu)
./scripts/run-qemu.sh --iso

# Boot dengan blank virtual disk 4GB (/dev/vda) untuk mencoba 'install --disk /dev/vda'
./scripts/run-qemu.sh --with-disk

# Boot langsung dalam mode Factory Reset (rustos.fresh=1)
./scripts/run-qemu.sh --fresh
```
*(Untuk keluar dari QEMU `-nographic`: tekan `Ctrl+A`, lalu tekan `X`.)*

---

## Penggunaan di Dalam RustCodeOS

Setelah boot, PID 1 `rustos-init` otomatis menyalakan jaringan, menjalankan `ip-rotator --daemon`, dan membuka `rustos-shell`:

```text
rustcode-os:/# sysinfo
rustcode-os:/# opencode --version
rustcode-os:/# opencode
```

### Rotate IP Address

```text
# Cek status IP rotator
rustcode-os:/# ip status

# Mode 1: Proxy Pool (HTTP & SOCKS5 upstream)
rustcode-os:/# ip mode proxy_pool
rustcode-os:/# ip add-proxy http://user:pass@198.51.100.10:8080
rustcode-os:/# ip add-proxy socks5://198.51.100.11:1080
rustcode-os:/# ip interval 120
rustcode-os:/# rotate-ip
rustcode-os:/# ip test-ip

# Mode 2: Tor (ControlPort NEWNYM)
rustcode-os:/# ip mode tor
rustcode-os:/# rotate-ip

# Mode 3: WireGuard (letakkan file .conf di /etc/rustcode/wireguard/)
rustcode-os:/# ip mode wireguard
rustcode-os:/# rotate-ip

# Mode 4: MAC Randomization + DHCP Renew
rustcode-os:/# ip mode dhcp_mac
rustcode-os:/# rotate-ip
```

Semua command `opencode` otomatis membaca `/run/ip-rotator.env` sehingga trafik API langsung mengikuti IP terbaru hasil rotasi tanpa perlu konfigurasi manual.

### Fresh Install & Factory Reset di Dalam OS

```text
# Lihat daftar disk yang tersedia
rustcode-os:/# install --list-disks

# Fresh install RustCodeOS + OpenCode ke disk kosong (/dev/vda)
rustcode-os:/# install --disk /dev/vda

# Factory Reset: hapus semua state & reinstall bersih OS + OpenCode dari nol
rustcode-os:/# fresh-install --yes

# Factory Reset + unduh ulang OpenCode versi terbaru dari GitHub
rustcode-os:/# fresh-install --yes --reinstall-opencode
```
