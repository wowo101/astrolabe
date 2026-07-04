#!/usr/bin/env bash
# Install Astrolabe for standalone use: drop the binary + a .desktop entry +
# icon into the XDG user dirs, so it launches from your app menu (and can be the
# default folder handler) without `mise run`.
#
# Works two ways:
#   • from a release tarball — uses the prebuilt `astrolabe` next to this script;
#   • from the repo — builds the release binary first.
#
# User-level by default (no sudo). Override the location with PREFIX, e.g.
#   PREFIX=/usr/local sudo dist/install.sh
set -euo pipefail

APP_ID="dev.wopperer.Astrolabe"
FEATURES="console,syntax,treemap,pdf"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DESKTOP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/scalable/apps"

here="$(cd "$(dirname "$0")" && pwd)"
if [ -x "$here/astrolabe" ]; then
    # Release-tarball layout: prebuilt binary + assets sit next to this script.
    bin="$here/astrolabe"
    assets="$here"
else
    # Repo layout: build the release binary; assets live in dist/.
    repo_root="$(cd "$here/.." && pwd)"
    echo "Building release binary (features: $FEATURES)…"
    ( cd "$repo_root" && cargo build --release --features "$FEATURES" )
    bin="$repo_root/target/release/astrolabe"
    assets="$repo_root/dist"
fi

mkdir -p "$BIN_DIR" "$DESKTOP_DIR" "$ICON_DIR"
install -m755 "$bin" "$BIN_DIR/astrolabe"

# .desktop with an absolute Exec (graphical launchers don't inherit your shell PATH).
sed "s|@EXEC@|$BIN_DIR/astrolabe|g" \
    "$assets/$APP_ID.desktop.in" > "$DESKTOP_DIR/$APP_ID.desktop"

# Icon (optional — without it the launcher just shows a generic icon).
if [ -f "$assets/$APP_ID.svg" ]; then
    install -m644 "$assets/$APP_ID.svg" "$ICON_DIR/$APP_ID.svg"
    echo "Installed icon → $ICON_DIR/$APP_ID.svg"
fi

# Refresh the desktop/icon caches (best-effort; harmless if the tools are absent).
command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && \
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true

echo "Installed → $BIN_DIR/astrolabe. 'Astrolabe' should appear in your launcher."
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "Note: $BIN_DIR is not on your PATH — add it to launch 'astrolabe' from a terminal." ;;
esac
