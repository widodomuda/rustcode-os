#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
ISO_DIR="$ROOT_DIR/build/iso"

if [[ ! -f "$DIST_DIR/vmlinuz" || ! -f "$DIST_DIR/initramfs.cpio.gz" ]]; then
    echo "[iso] ERROR: dist/vmlinuz and dist/initramfs.cpio.gz are required first." >&2
    exit 1
fi

echo "[iso] Building bootable hybrid BIOS+UEFI ISO -> $DIST_DIR/rustcode-os.iso..."
rm -rf "$ISO_DIR"
mkdir -p "$ISO_DIR/boot/grub"

cp "$DIST_DIR/vmlinuz" "$ISO_DIR/boot/vmlinuz"
cp "$DIST_DIR/initramfs.cpio.gz" "$ISO_DIR/boot/initramfs.cpio.gz"

cat > "$ISO_DIR/boot/grub/grub.cfg" << 'EOF'
set timeout=5
set default=0

serial --unit=0 --speed=115200
terminal_input console serial
terminal_output console serial

menuentry "RustCodeOS 0.1.0 (Live — OpenCode + Modular IP Rotator)" {
    linux /boot/vmlinuz console=tty0 console=ttyS0,115200 rdinit=/init quiet
    initrd /boot/initramfs.cpio.gz
}

menuentry "RustCodeOS 0.1.0 (Fresh Factory Reset — Wipe & Reinstall)" {
    linux /boot/vmlinuz console=tty0 console=ttyS0,115200 rdinit=/init rustos.fresh=1
    initrd /boot/initramfs.cpio.gz
}

menuentry "RustCodeOS 0.1.0 (Verbose Kernel Debug Boot)" {
    linux /boot/vmlinuz console=tty0 console=ttyS0,115200 rdinit=/init
    initrd /boot/initramfs.cpio.gz
}
EOF

grub-mkrescue -o "$DIST_DIR/rustcode-os.iso" "$ISO_DIR" >/dev/null 2>&1

echo "[iso] Ready: $DIST_DIR/rustcode-os.iso ($(du -h "$DIST_DIR/rustcode-os.iso" | awk '{print $1}'))"
