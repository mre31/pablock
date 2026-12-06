#!/usr/bin/env bash
# Build pablock and install it for the current user (no root needed).
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor/512x512/apps"

cargo build --release

install -d "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
install -m 0755 target/release/pablock "$BIN_DIR/pablock"
install -m 0644 packaging/pablock.desktop "$APP_DIR/pablock.desktop"
install -m 0644 packaging/pablock.png "$ICON_DIR/pablock.png"
# drop the placeholder icon from older installs so the real logo wins
rm -f "$DATA_DIR/icons/hicolor/scalable/apps/pablock.svg"

command -v update-desktop-database >/dev/null && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$DATA_DIR/icons/hicolor" >/dev/null 2>&1 || true

echo "installed: $BIN_DIR/pablock"
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "note: $BIN_DIR is not on your PATH — add it to use \`pablock\` from a terminal" ;;
esac
echo "next: pablock init"
