#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"

MODE="direct"
WITH_DISK="0"
MEM="${QEMU_MEM:-1536M}"
CPUS="${QEMU_CPUS:-2}"
EXTRA_APPEND=""

for arg in "$@"; do
    case "$arg" in
        --iso) MODE="iso" ;;
        --with-disk) WITH_DISK="1" ;;
        --fresh) EXTRA_APPEND="rustos.fresh=1" ;;
    esac
done

QEMU_ARGS=(
    -m "$MEM"
    -smp "$CPUS"
    -nographic
    -no-reboot
    -netdev "user,id=net0"
    -device "virtio-net-pci,netdev=net0"
)

if [[ -r /dev/kvm && -w /dev/kvm ]]; then
    QEMU_ARGS+=(-enable-kvm -cpu host)
else
    QEMU_ARGS+=(-cpu max)
fi

if [[ "$WITH_DISK" == "1" ]]; then
    DISK_IMG="$DIST_DIR/target-disk.qcow2"
    if [[ ! -f "$DISK_IMG" ]]; then
        echo "[qemu] Creating blank 4G virtual disk: $DISK_IMG"
        qemu-img create -f qcow2 "$DISK_IMG" 4G >/dev/null
    fi
    QEMU_ARGS+=(-drive "file=$DISK_IMG,format=qcow2,if=virtio")
fi

if [[ "$MODE" == "iso" ]]; then
    echo "[qemu] Booting ISO: $DIST_DIR/rustcode-os.iso (Ctrl-A then X to exit QEMU)"
    exec qemu-system-x86_64 "${QEMU_ARGS[@]}" -cdrom "$DIST_DIR/rustcode-os.iso" -boot d
else
    echo "[qemu] Direct booting RustCodeOS (Ctrl-A then X to exit QEMU)"
    exec qemu-system-x86_64 "${QEMU_ARGS[@]}" \
        -kernel "$DIST_DIR/vmlinuz" \
        -initrd "$DIST_DIR/initramfs.cpio.gz" \
        -append "console=ttyS0,115200 rdinit=/init quiet $EXTRA_APPEND"
fi
