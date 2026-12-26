#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$ROOT_DIR/build/opencode"
REPO="${OPENCODE_REPO:-anomalyco/opencode}"
ASSET="${OPENCODE_ASSET:-opencode-linux-x64-baseline.tar.gz}"

mkdir -p "$OUT_DIR"

if [[ -x "$OUT_DIR/opencode" && -f "$OUT_DIR/opencode.tar.gz" && "${FORCE:-0}" != "1" ]]; then
    echo "[opencode] Already present: $OUT_DIR/opencode (set FORCE=1 to re-fetch)"
    exit 0
fi

echo "[opencode] Downloading $ASSET from github.com/$REPO..."
rm -f "$OUT_DIR/opencode.tar.gz" "$OUT_DIR/opencode"

if command -v gh >/dev/null 2>&1; then
    TAG="$(gh release list --repo "$REPO" --exclude-pre-releases --limit 1 --json tagName --jq '.[0].tagName' 2>/dev/null || true)"
    if [[ -n "$TAG" ]]; then
        echo "[opencode] Resolved latest stable release: $TAG"
        gh release download "$TAG" --repo "$REPO" --pattern "$ASSET" --output "$OUT_DIR/opencode.tar.gz" --clobber
    fi
fi

if [[ ! -f "$OUT_DIR/opencode.tar.gz" ]]; then
    URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"
    echo "[opencode] Fetching via curl: $URL"
    curl -fsSL -o "$OUT_DIR/opencode.tar.gz" "$URL"
fi

tar -xzf "$OUT_DIR/opencode.tar.gz" -C "$OUT_DIR"
if [[ ! -x "$OUT_DIR/opencode" ]]; then
    BIN_FOUND="$(find "$OUT_DIR" -type f -name 'opencode' | head -n1 || true)"
    if [[ -n "$BIN_FOUND" ]]; then
        mv "$BIN_FOUND" "$OUT_DIR/opencode"
    fi
fi
chmod +x "$OUT_DIR/opencode"

echo "[opencode] Ready: $OUT_DIR/opencode ($(du -h "$OUT_DIR/opencode" | awk '{print $1}'))"
file "$OUT_DIR/opencode" || true
