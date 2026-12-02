#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Make Astrolabe the desktop's file manager: the default handler for folders
# (inode/directory, so `xdg-open DIR` and "Open folder" land in it) and the
# provider of org.freedesktop.FileManager1 (so other apps' "Show in folder" does).
#
# Records the explicit folder handler it replaces (or `none`) under
# $XDG_STATE_HOME/astrolabe, so unset-default.sh can put things back. Needs an
# installed Astrolabe (install.sh), with the same PREFIX. xdg-mime writes through
# a symlinked mimeapps.list (e.g. a GNU Stow link), so the link survives.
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

# The explicit inode/directory default in the user's mimeapps lists, if any: the
# [Default Applications] section of each desktop's own list, then mimeapps.list.
explicit_default() {
    local cfg="${XDG_CONFIG_HOME:-$HOME/.config}" desk f found
    local -a desks files=()
    IFS=: read -ra desks <<< "${XDG_CURRENT_DESKTOP:-}"
    for desk in "${desks[@]}"; do
        [ -n "$desk" ] && files+=("$cfg/${desk,,}-mimeapps.list")
    done
    files+=("$cfg/mimeapps.list")
    for f in "${files[@]}"; do
        [ -f "$f" ] || continue
        found="$(awk -F= '/^\[/{sec=$0} sec=="[Default Applications]" && $1=="inode/directory" {print $2; exit}' "$f")"
        found="${found%%;*}"
        if [ -n "$found" ]; then
            printf '%s\n' "$found"
            return 0
        fi
    done
}

mkdir -p "$STATE_DIR"

# 1. Folder handler. Record the explicit default it replaces, or `none` when there
#    was none (unset-default.sh then removes the line instead of leaving Astrolabe
#    pinned). A re-run keeps the first record.
if [ ! -f "$STATE_DIR/previous-folder-handler" ]; then
    previous="$(explicit_default)"
    [ "$previous" = "$DESKTOP" ] && previous=""  # pinned earlier by hand
    printf '%s\n' "${previous:-none}" > "$STATE_DIR/previous-folder-handler"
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

# Astrolabe serves FileManager1 while GIO sees it as the default, which can differ
# from xdg-mime's answer (a desktop-specific mimeapps list wins in GIO).
gio_ok=1
if command -v gio >/dev/null 2>&1; then
    seen="$(gio mime inode/directory 2>/dev/null | head -n1 || true)"
    case "$seen" in
        *"$DESKTOP"*) ;;
        *)
            gio_ok=0
            echo "Warning: GIO still reports: $seen" >&2
            echo "  Astrolabe won't serve \"Show in folder\" until GIO sees it as the default." >&2
            ;;
    esac
fi

echo "Astrolabe is now the default folder handler."
if [ "$gio_ok" = 1 ]; then
    echo "It serves \"Show in folder\"; a running Astrolabe takes the role over at once."
fi
echo "  restored by unset-default: $(head -n1 "$STATE_DIR/previous-folder-handler") (in $STATE_DIR)"
echo "  D-Bus service:             $SERVICE"
echo "Revert with unset-default.sh (mise run unset-default)."
