#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "============================================================"
echo "  RustCodeOS — Build From Scratch Pipeline"
echo "============================================================"

"$ROOT_DIR/scripts/fetch-kernel.sh" "$@"
"$ROOT_DIR/scripts/fetch-opencode.sh"
"$ROOT_DIR/scripts/build-rootfs.sh"
"$ROOT_DIR/scripts/build-iso.sh"

echo "============================================================"
echo "  Build complete! Artifacts in: $ROOT_DIR/dist/"
ls -lh "$ROOT_DIR/dist/"
echo "  Run in QEMU: ./scripts/run-qemu.sh [--iso] [--with-disk]"
echo "============================================================"
