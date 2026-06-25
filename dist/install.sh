#!/usr/bin/env bash
# Install Space Explorer for standalone use: build the release binary and drop a
# .desktop entry + icon into the XDG user dirs, so it launches from your app menu
# (and can be the default folder handler) without `mise run`.
#
# User-level by default (no sudo). Override the location with PREFIX, e.g.
#   PREFIX=/usr/local sudo dist/install.sh
set -euo pipefail

APP_ID="dev.wopperer.SpaceExplorer"
FEATURES="console,syntax,treemap,pdf"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DESKTOP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/scalable/apps"

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

echo "Building release binary (features: $FEATURES)…"
cargo build --release --features "$FEATURES"

mkdir -p "$BIN_DIR" "$DESKTOP_DIR" "$ICON_DIR"
install -m755 target/release/space-explorer "$BIN_DIR/space-explorer"

# .desktop with an absolute Exec (see the template's note).
sed "s|@EXEC@|$BIN_DIR/space-explorer|g" \
    "dist/$APP_ID.desktop.in" > "$DESKTOP_DIR/$APP_ID.desktop"

# Icon is optional until you've chosen one — see dist/README.md. Without it the
# launcher just shows a generic icon; the app is otherwise fully installed.
if [ -f "dist/$APP_ID.svg" ]; then
    install -m644 "dist/$APP_ID.svg" "$ICON_DIR/$APP_ID.svg"
    echo "Installed icon → $ICON_DIR/$APP_ID.svg"
else
    echo "No icon at dist/$APP_ID.svg yet (generic icon for now — drop an SVG there and re-run)."
fi

# Refresh the desktop/icon caches (best-effort; harmless if the tools are absent).
command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && \
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true

echo "Installed. 'Space Explorer' should appear in your launcher."
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "Note: $BIN_DIR is not on your PATH — add it so the 'explore' command works too." ;;
esac
