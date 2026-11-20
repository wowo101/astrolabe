#!/usr/bin/env bash
# Undo set-default.sh: hand folders back to the previous handler and remove
# Astrolabe's org.freedesktop.FileManager1 D-Bus service ("Show in folder").
#
# Restores the handler recorded under $XDG_STATE_HOME/astrolabe. Leaves the
# default alone if it is no longer Astrolabe (it was changed since), and is a
# no-op when Astrolabe was never made the default.
set -euo pipefail

APP_ID="dev.wopperer.Astrolabe"
DESKTOP="$APP_ID.desktop"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/astrolabe"
SERVICE="$DATA_HOME/dbus-1/services/org.freedesktop.FileManager1.service"
MARKER="# Written by Astrolabe's set-default.sh"

# 1. Folder handler.
current="$(xdg-mime query default inode/directory 2>/dev/null || true)"
previous=""
[ -f "$STATE_DIR/previous-folder-handler" ] && previous="$(head -n1 "$STATE_DIR/previous-folder-handler")"
if [ "$current" = "$DESKTOP" ]; then
    if [ -n "$previous" ]; then
        xdg-mime default "$previous" inode/directory
        echo "Folder handler restored → $previous"
    else
        echo "No previous folder handler recorded; Astrolabe stays the default." >&2
        echo "  Choose one with: xdg-mime default <app>.desktop inode/directory" >&2
    fi
else
    echo "Folder handler is ${current:-(none)}, not Astrolabe — left as is."
fi
rm -f "$STATE_DIR/previous-folder-handler"

# 2. The D-Bus service: remove ours, put back one it displaced.
if [ -f "$SERVICE" ] && grep -qxF "$MARKER" "$SERVICE"; then
    rm -f "$SERVICE"
    echo "Removed $SERVICE"
fi
if [ -f "$STATE_DIR/FileManager1.service.previous" ] && [ ! -e "$SERVICE" ]; then
    mv "$STATE_DIR/FileManager1.service.previous" "$SERVICE"
    echo "Restored the previous $SERVICE"
fi
gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1 || true

rmdir "$STATE_DIR" 2>/dev/null || true
echo "A running Astrolabe keeps serving \"Show in folder\" until it quits (Ctrl+Q)."
