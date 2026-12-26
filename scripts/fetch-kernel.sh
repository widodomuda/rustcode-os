#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="$ROOT_DIR/build/kernel"
DIST_DIR="$ROOT_DIR/dist"
mkdir -p "$BUILD_DIR" "$DIST_DIR"

if [[ "${1:-}" == "--from-source" ]]; then
    KVER="${KERNEL_VERSION:-6.8.12}"
    echo "[kernel] Building Linux $KVER from source..."
    cd "$BUILD_DIR"
    if [[ ! -d "linux-$KVER" ]]; then
        curl -fsSL "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-${KVER}.tar.xz" -o "linux-${KVER}.tar.xz"
        tar -xf "linux-${KVER}.tar.xz"
    fi
    cd "linux-$KVER"
    make defconfig
    ./scripts/config --enable VIRTIO --enable VIRTIO_PCI --enable VIRTIO_NET --enable VIRTIO_BLK \
        --enable E1000 --enable EXT4_FS --enable VFAT_FS --enable TUN --enable WIREGUARD \
        --enable DEVTMPFS --enable DEVTMPFS_MOUNT --enable OVERLAY_FS --enable SQUASHFS
    make olddefconfig
    make -j"$(nproc)" bzImage
    cp arch/x86/boot/bzImage "$DIST_DIR/vmlinuz"
    echo "[kernel] Built custom kernel -> $DIST_DIR/vmlinuz"
    exit 0
fi

if [[ -f "$DIST_DIR/vmlinuz" && "${FORCE:-0}" != "1" ]]; then
    echo "[kernel] Already present: $DIST_DIR/vmlinuz (set FORCE=1 to re-fetch)"
    exit 0
fi

echo "[kernel] Fetching Ubuntu Linux x86_64 kernel image (vmlinuz)..."
cd "$BUILD_DIR"

# Find latest linux-image-unsigned-*-generic or linux-image-*-generic candidate
KPKG="$(apt-cache depends linux-image-virtual | awk '/Depends: linux-image-/ {print $2; exit}')"
if [[ -z "$KPKG" ]]; then
    KPKG="linux-image-unsigned-6.8.0-31-generic"
fi
echo "[kernel] Downloading package: $KPKG"
rm -f linux-image-*.deb
apt-get download "$KPKG"

DEB_FILE="$(ls -1 linux-image-*.deb | head -n1)"
rm -rf extracted
mkdir -p extracted
dpkg-deb -x "$DEB_FILE" extracted

VMLINUZ="$(find extracted/boot -maxdepth 1 -name 'vmlinuz-*' | head -n1)"
if [[ -z "$VMLINUZ" ]]; then
    echo "[kernel] ERROR: vmlinuz not found inside $DEB_FILE" >&2
    exit 1
fi

cp "$VMLINUZ" "$DIST_DIR/vmlinuz"
chmod 644 "$DIST_DIR/vmlinuz"

# Also copy kernel config if available for inspection
KCFG="$(find extracted/boot -maxdepth 1 -name 'config-*' | head -n1 || true)"
if [[ -n "$KCFG" ]]; then
    cp "$KCFG" "$BUILD_DIR/kernel.config"
fi

echo "[kernel] Ready: $DIST_DIR/vmlinuz ($(du -h "$DIST_DIR/vmlinuz" | awk '{print $1}'))"
