#!/usr/bin/env bash
# Make Astrolabe the desktop's file manager: the default handler for folders
# (inode/directory, so `xdg-open DIR` and "Open folder" land in it) and the
# provider of org.freedesktop.FileManager1 (so other apps' "Show in folder" does).
#
# Records the previous folder handler under $XDG_STATE_HOME/astrolabe, so
# unset-default.sh can put it back. Needs an installed Astrolabe (install.sh),
# with the same PREFIX.
set -euo pipefail

APP_ID="dev.wopperer.Astrolabe"
DESKTOP="$APP_ID.desktop"
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/astrolabe"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/astrolabe"
SERVICE="$DATA_HOME/dbus-1/services/org.freedesktop.FileManager1.service"
# Marks the service file as ours, so unset-default.sh only ever removes its own.
MARKER="# Written by Astrolabe's set-default.sh"

if [ ! -x "$BIN" ]; then
    echo "No installed Astrolabe at $BIN — run install.sh (mise run install) first." >&2
    exit 1
fi

mkdir -p "$STATE_DIR"

# 1. Folder handler. Remember what it was, unless it already is Astrolabe (a re-run
#    must not overwrite the real previous handler with Astrolabe itself).
previous="$(xdg-mime query default inode/directory 2>/dev/null || true)"
if [ "$previous" != "$DESKTOP" ]; then
    printf '%s\n' "$previous" > "$STATE_DIR/previous-folder-handler"
fi
xdg-mime default "$DESKTOP" inode/directory

# 2. "Show in folder": a session D-Bus service, so the bus can start Astrolabe for a
#    FileManager1 call when it isn't running. A user service file outranks the system
#    one (e.g. Nautilus's). One that isn't ours is kept aside for unset-default.sh.
mkdir -p "$(dirname "$SERVICE")"
if [ -f "$SERVICE" ] && ! grep -qxF "$MARKER" "$SERVICE"; then
    cp "$SERVICE" "$STATE_DIR/FileManager1.service.previous"
fi
cat > "$SERVICE" <<EOF
$MARKER
[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec=$BIN --gapplication-service
EOF
# Ask the session bus to re-read its service files (dbus-broker doesn't watch them).
gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1 || true

# Astrolabe decides whether to serve FileManager1 from GIO's view of the default,
# which can differ from xdg-mime's (a desktop-specific mimeapps list wins in GIO).
if command -v gio >/dev/null 2>&1; then
    seen="$(gio mime inode/directory 2>/dev/null | head -n1 || true)"
    case "$seen" in
        *"$DESKTOP"*) ;;
        *) echo "Warning: GIO still reports: $seen" >&2
           echo "  Astrolabe won't serve \"Show in folder\" until GIO sees it as the default." >&2 ;;
    esac
fi

echo "Astrolabe is now the default folder handler and serves \"Show in folder\"."
echo "  previous handler: ${previous:-(none)} (saved in $STATE_DIR)"
echo "  D-Bus service:    $SERVICE"
echo "A running Astrolabe picks up the FileManager1 role at its next start;"
echo "close every Astrolabe window (or Ctrl+Q) to restart it. Revert with unset-default.sh."
