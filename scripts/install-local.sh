#!/usr/bin/env bash
# Install Nanuq for the current user (dash icon + icons + binary).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN_DIR="${CARGO_HOME:-$HOME/.cargo}/bin"

echo "==> Building release binary…"
cargo build --release --manifest-path "$ROOT/Cargo.toml"

echo "==> Installing binary to $BIN_DIR/nanuq"
install -Dm755 "$ROOT/target/release/nanuq" "$BIN_DIR/nanuq"

echo "==> Installing icons…"
for size in 16x16 32x32 48x48 64x64 128x128 256x256; do
  src="$ROOT/assets/icons/hicolor/$size/apps/ca.voxelnorth.Nanuq.png"
  if [[ -f "$src" ]]; then
    install -Dm644 "$src" "$PREFIX/icons/hicolor/$size/apps/ca.voxelnorth.Nanuq.png"
  fi
done
if [[ -f "$ROOT/assets/icons/hicolor/scalable/apps/ca.voxelnorth.Nanuq.svg" ]]; then
  install -Dm644 \
    "$ROOT/assets/icons/hicolor/scalable/apps/ca.voxelnorth.Nanuq.svg" \
    "$PREFIX/icons/hicolor/scalable/apps/ca.voxelnorth.Nanuq.svg"
fi

echo "==> Installing desktop entry…"
# Point Exec/TryExec at the installed binary (absolute path so Overview
# launch works even when ~/.cargo/bin is not on the GUI session PATH).
sed \
  -e "s|^Exec=.*|Exec=$BIN_DIR/nanuq|" \
  -e "s|^TryExec=.*|TryExec=$BIN_DIR/nanuq|" \
  "$ROOT/data/ca.voxelnorth.Nanuq.desktop" \
  > /tmp/ca.voxelnorth.Nanuq.desktop
install -Dm644 /tmp/ca.voxelnorth.Nanuq.desktop \
  "$PREFIX/applications/ca.voxelnorth.Nanuq.desktop"

echo "==> Installing bundled sound…"
install -Dm644 "$ROOT/assets/sounds/ta-da.wav" \
  "$PREFIX/nanuq/sounds/ta-da.wav"

# Also place assets next to a share path the app searches
# App looks in /usr/share/nanuq and relative to binary; we add a symlink-friendly path:
mkdir -p "$HOME/.local/share/nanuq/sounds"
install -Dm644 "$ROOT/assets/sounds/ta-da.wav" \
  "$HOME/.local/share/nanuq/sounds/ta-da.wav"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$PREFIX/applications" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$PREFIX/icons/hicolor" 2>/dev/null || true
fi

echo ""
echo "Nanuq installed."
echo "  Binary:  $BIN_DIR/nanuq"
echo "  Launcher: search for “Nanuq” in the app grid / dash"
echo "  Config:  ~/.config/nanuq/"
echo ""
echo "Ensure $BIN_DIR is on your PATH, then run: nanuq"
