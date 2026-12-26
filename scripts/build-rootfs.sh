#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOTFS="$ROOT_DIR/build/rootfs"
DIST_DIR="$ROOT_DIR/dist"
TARGET="x86_64-unknown-linux-musl"

mkdir -p "$DIST_DIR"

echo "[rust] Building static musl binaries for RustCodeOS..."
cd "$ROOT_DIR"
cargo build --release --target "$TARGET"

BIN_DIR="$ROOT_DIR/target/$TARGET/release"

echo "[rootfs] Assembling minimal RustCodeOS filesystem in $ROOTFS..."
rm -rf "$ROOTFS"
mkdir -p \
    "$ROOTFS/bin" \
    "$ROOTFS/sbin" \
    "$ROOTFS/usr/bin" \
    "$ROOTFS/usr/sbin" \
    "$ROOTFS/usr/local/bin" \
    "$ROOTFS/lib" \
    "$ROOTFS/lib64" \
    "$ROOTFS/etc/rustcode/wireguard" \
    "$ROOTFS/etc/ssl/certs" \
    "$ROOTFS/opt/rustcode/pristine/etc" \
    "$ROOTFS/opt/rustcode/boot" \
    "$ROOTFS/boot" \
    "$ROOTFS/proc" \
    "$ROOTFS/sys" \
    "$ROOTFS/dev" \
    "$ROOTFS/dev/pts" \
    "$ROOTFS/run" \
    "$ROOTFS/tmp" \
    "$ROOTFS/root" \
    "$ROOTFS/data" \
    "$ROOTFS/mnt" \
    "$ROOTFS/var/log/rustcode"

# 1. Install Rust OS core binaries
cp "$BIN_DIR/rustos-init"    "$ROOTFS/init"
cp "$BIN_DIR/rustos-init"    "$ROOTFS/sbin/init"
cp "$BIN_DIR/ip-rotator"     "$ROOTFS/usr/sbin/ip-rotator"
cp "$BIN_DIR/rustos-shell"   "$ROOTFS/usr/bin/rustos-shell"
cp "$BIN_DIR/rustos-install" "$ROOTFS/usr/sbin/rustos-install"
chmod 755 "$ROOTFS/init" "$ROOTFS/sbin/init" \
    "$ROOTFS/usr/sbin/ip-rotator" "$ROOTFS/usr/bin/rustos-shell" "$ROOTFS/usr/sbin/rustos-install"

ln -sf /usr/sbin/ip-rotator     "$ROOTFS/usr/bin/ip-rotator"
ln -sf /usr/sbin/rustos-install "$ROOTFS/usr/bin/rustos-install"

# 2. Install BusyBox static for core POSIX utilities (ip, udhcpc, tar, fdisk, mount, sh)
BUSYBOX_BIN="$(command -v busybox || true)"
if [[ -z "$BUSYBOX_BIN" ]]; then
    echo "[rootfs] ERROR: busybox not found. Install busybox-static." >&2
    exit 1
fi
cp "$BUSYBOX_BIN" "$ROOTFS/bin/busybox"
chmod 755 "$ROOTFS/bin/busybox"

for cmd in sh ash ls cat echo cp mv rm mkdir rmdir ln chmod chown touch ps kill sleep \
           grep sed awk head tail wc cut sort uniq tr find xargs which env clear date \
           uname df du free top ping wget tar gzip gunzip mount umount ip udhcpc \
           fdisk mdev modprobe insmod lsmod vi dd sync reboot poweroff hostname \
           id whoami stat readlink dirname basename mktemp true false test; do
    ln -sf /bin/busybox "$ROOTFS/bin/$cmd"
done
ln -sf /bin/busybox "$ROOTFS/sbin/ip"
ln -sf /bin/busybox "$ROOTFS/sbin/udhcpc"
ln -sf /bin/busybox "$ROOTFS/sbin/fdisk"
ln -sf /bin/busybox "$ROOTFS/sbin/mdev"
ln -sf /bin/busybox "$ROOTFS/sbin/modprobe"

# Helper to copy dynamically linked binary + its required shared libraries
copy_with_libs() {
    local bin_path="$1"
    local dest_path="$2"
    [[ -x "$bin_path" ]] || return 0
    cp "$bin_path" "$dest_path"
    chmod 755 "$dest_path"
    ldd "$bin_path" 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i ~ /^\//) print $i}' | while read -r lib; do
        if [[ -f "$lib" ]]; then
            local target_lib="$ROOTFS$lib"
            mkdir -p "$(dirname "$target_lib")"
            if [[ ! -e "$target_lib" ]]; then
                cp -L "$lib" "$target_lib"
            fi
        fi
    done
}

# 3. Install disk formatting & partitioning tools for in-OS fresh disk install
for tool in /usr/sbin/mkfs.ext4 /sbin/mkfs.ext4 /usr/sbin/mkfs.vfat /sbin/mkfs.vfat /usr/sbin/parted /sbin/parted; do
    if [[ -x "$tool" ]]; then
        base="$(basename "$tool")"
        if [[ ! -x "$ROOTFS/sbin/$base" ]]; then
            copy_with_libs "$tool" "$ROOTFS/sbin/$base"
        fi
    fi
done

# Optional curl for online --reinstall-opencode
if command -v curl >/dev/null 2>&1; then
    copy_with_libs "$(command -v curl)" "$ROOTFS/usr/bin/curl"
fi

# 4. Install real OpenCode binary + SHA-256 integrity file (and optional pristine backup)
OPENCODE_BIN="$ROOT_DIR/build/opencode/opencode"
OPENCODE_TAR="$ROOT_DIR/build/opencode/opencode.tar.gz"
if [[ -x "$OPENCODE_BIN" ]]; then
    copy_with_libs "$OPENCODE_BIN" "$ROOTFS/usr/local/bin/opencode"
    # Copy glibc NSS/DNS libraries loaded dynamically via dlopen for DNS resolution
    for nss_lib in /lib/x86_64-linux-gnu/libnss_dns.so.2 /lib/x86_64-linux-gnu/libnss_files.so.2 /lib/x86_64-linux-gnu/libresolv.so.2; do
        if [[ -f "$nss_lib" ]]; then
            mkdir -p "$ROOTFS$(dirname "$nss_lib")"
            cp -L "$nss_lib" "$ROOTFS$nss_lib"
        fi
    done
    sha256sum "$OPENCODE_BIN" | awk '{print $1}' > "$ROOTFS/opt/rustcode/pristine/opencode.sha256"
    if [[ "${BUNDLE_PRISTINE_OPENCODE:-0}" == "1" && -f "$OPENCODE_TAR" ]]; then
        cp "$OPENCODE_TAR" "$ROOTFS/opt/rustcode/pristine/opencode.tar.gz"
    fi
    echo "[rootfs] Bundled real OpenCode binary + SHA-256 pristine manifest"
else
    echo "[rootfs] WARN: OpenCode binary not found in $OPENCODE_BIN (run scripts/fetch-opencode.sh first)"
fi

# 5. TLS CA certificates (essential for OpenCode HTTPS APIs)
if [[ -f /etc/ssl/certs/ca-certificates.crt ]]; then
    cp /etc/ssl/certs/ca-certificates.crt "$ROOTFS/etc/ssl/certs/ca-certificates.crt"
fi

# 6. Base Linux /etc files
cat > "$ROOTFS/etc/passwd" << 'EOF'
root:x:0:0:root:/root:/usr/bin/rustos-shell
nobody:x:65534:65534:nobody:/nonexistent:/bin/false
EOF

cat > "$ROOTFS/etc/group" << 'EOF'
root:x:0:
tty:x:5:
nogroup:x:65534:
EOF

cat > "$ROOTFS/etc/hosts" << 'EOF'
127.0.0.1   localhost rustcode-os
::1         localhost ip6-localhost ip6-loopback
EOF

cat > "$ROOTFS/etc/nsswitch.conf" << 'EOF'
passwd: files
group: files
hosts: files dns
EOF

cat > "$ROOTFS/etc/os-release" << 'EOF'
NAME="RustCodeOS"
VERSION="0.1.0"
ID=rustcodeos
PRETTY_NAME="RustCodeOS 0.1.0 (Rust Userspace + OpenCode + IP Rotator)"
EOF

# 7. RustCodeOS configs + pristine copy
cp "$ROOT_DIR/config/os.conf"         "$ROOTFS/etc/rustcode/os.conf"
cp "$ROOT_DIR/config/ip-rotator.conf" "$ROOTFS/etc/rustcode/ip-rotator.conf"
cp "$ROOT_DIR/config/proxies.list"    "$ROOTFS/etc/rustcode/proxies.list"
cp "$ROOT_DIR/config/udhcpc.script"   "$ROOTFS/etc/rustcode/udhcpc.script"
chmod 755 "$ROOTFS/etc/rustcode/udhcpc.script"

cp "$ROOT_DIR/config/os.conf"         "$ROOTFS/opt/rustcode/pristine/etc/os.conf"
cp "$ROOT_DIR/config/ip-rotator.conf" "$ROOTFS/opt/rustcode/pristine/etc/ip-rotator.conf"
cp "$ROOT_DIR/config/proxies.list"    "$ROOTFS/opt/rustcode/pristine/etc/proxies.list"
cp "$ROOT_DIR/config/udhcpc.script"   "$ROOTFS/opt/rustcode/pristine/etc/udhcpc.script"
chmod 755 "$ROOTFS/opt/rustcode/pristine/etc/udhcpc.script"

# 8. Pack initramfs.cpio.gz
echo "[rootfs] Packing initramfs -> $DIST_DIR/initramfs.cpio.gz..."
(cd "$ROOTFS" && find . -print0 | cpio --null -ov --format=newc 2>/dev/null | gzip -6 > "$DIST_DIR/initramfs.cpio.gz")

echo "[rootfs] Done! initramfs size: $(du -h "$DIST_DIR/initramfs.cpio.gz" | awk '{print $1}')"
