#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Install Astrolabe for standalone use: drop the binary + a .desktop entry +
# icon into the XDG user dirs, so it launches from your app menu without `mise run`.
# It becomes *offerable* as a folder handler (the .desktop lists inode/directory) but
# is not made the default: set-default.sh does that, and unset-default.sh reverts it.
#
# Works two ways:
#   • from a release tarball — uses the prebuilt `astrolabe` next to this script;
#   • from the repo — builds the release binary first.
#
# User-level by default (no sudo). For a system-wide install from the repo, build as
# yourself first, then install as root (sudo resets the environment, so pass PREFIX
# through `env`):
#   cargo build --release --features console,syntax,treemap,pdf
#   sudo env PREFIX=/usr/local dist/install.sh
set -euo pipefail

APP_ID="dev.wopperer.Astrolabe"
FEATURES="console,syntax,treemap,pdf"
PREFIX="${PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
DESKTOP_DIR="$PREFIX/share/applications"
ICON_HICOLOR="$PREFIX/share/icons/hicolor"
# Sizes to fan the 512 px master out into. 256 is the standard top size Linux
# launchers/docks reach for; the rest cover menus and HiDPI downscales.
ICON_SIZES="512 256 128 64 48"

here="$(cd "$(dirname "$0")" && pwd)"
if [ -x "$here/astrolabe" ]; then
    # Release-tarball layout: prebuilt binary + assets sit next to this script.
    bin="$here/astrolabe"
    assets="$here"
else
    # Repo layout: build the release binary; assets live in dist/.
    repo_root="$(cd "$here/.." && pwd)"
    bin="$repo_root/target/release/astrolabe"
    if [ "$(id -u)" -eq 0 ]; then
        # Root doesn't build: it would need root's toolchain and leave a root-owned target/.
        if [ ! -x "$bin" ]; then
            echo "No release build at $bin. Build it as yourself first:" >&2
            echo "  cargo build --release --features $FEATURES" >&2
            exit 1
        fi
        echo "Installing the existing release build ($bin)."
    else
        echo "Building release binary (features: $FEATURES)…"
        ( cd "$repo_root" && cargo build --release --features "$FEATURES" )
    fi
    assets="$repo_root/dist"
fi

mkdir -p "$BIN_DIR" "$DESKTOP_DIR"
install -m755 "$bin" "$BIN_DIR/astrolabe"

# .desktop with an absolute Exec (graphical launchers don't inherit your shell PATH).
sed "s|@EXEC@|$BIN_DIR/astrolabe|g" \
    "$assets/$APP_ID.desktop.in" > "$DESKTOP_DIR/$APP_ID.desktop"

# Icon (optional — without it the launcher just shows a generic icon). Ships as a 512 px
# master PNG; downscale it into each hicolor bucket if ImageMagick is present (crisper at
# menu sizes than a single file the theme downscales), else drop just the 512 in.
master="$assets/$APP_ID.png"
# Older installs put a full-colour SVG in scalable/; it would shadow the sized PNGs
# in icon lookup (scalable/ only carries the symbolic mark now), so clear it out.
rm -f "$ICON_HICOLOR/scalable/apps/$APP_ID.svg"
if [ -f "$master" ]; then
    magick=""
    command -v magick  >/dev/null 2>&1 && magick="magick"
    [ -z "$magick" ] && command -v convert >/dev/null 2>&1 && magick="convert"
    if [ -n "$magick" ]; then
        for s in $ICON_SIZES; do
            d="$ICON_HICOLOR/${s}x${s}/apps"
            mkdir -p "$d"
            "$magick" "$master" -resize "${s}x${s}" -strip "$d/$APP_ID.png"
        done
        echo "Installed icon (${ICON_SIZES// /, } px) → $ICON_HICOLOR"
    else
        d="$ICON_HICOLOR/512x512/apps"
        mkdir -p "$d"
        install -m644 "$master" "$d/$APP_ID.png"
        echo "Installed icon (512 px; install ImageMagick for a full size set) → $d"
    fi
fi

# Symbolic mark (monochrome; recolours with the theme). Size-adaptive: the small variant
# (spokes + diagonal dropped) goes in the small buckets, the full mark in the larger ones,
# so the icon theme picks the legible form per requested size. Nothing in-app requests it
# yet — it's here for theme completeness and reuse (brand mark, future headerbar/systray).
sym="$assets/$APP_ID-symbolic.svg"
sym_small="$assets/$APP_ID-symbolic-small.svg"
if [ -f "$sym" ] && [ -f "$sym_small" ]; then
    for d in 16x16 24x24; do
        dir="$ICON_HICOLOR/$d/apps"; mkdir -p "$dir"
        install -m644 "$sym_small" "$dir/$APP_ID-symbolic.svg"
    done
    for d in 32x32 scalable; do
        dir="$ICON_HICOLOR/$d/apps"; mkdir -p "$dir"
        install -m644 "$sym" "$dir/$APP_ID-symbolic.svg"
    done
    echo "Installed symbolic mark (small ≤24, full 32+/scalable) → $ICON_HICOLOR"
fi

# Refresh the desktop/icon caches (best-effort; harmless if the tools are absent).
command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && \
    gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" 2>/dev/null || true

echo "Installed → $BIN_DIR/astrolabe. 'Astrolabe' should appear in your launcher."
# install.sh writes no default. But with no *explicit* folder default in the user's
# mimeapps lists, a user-level desktop entry can win the implicit choice — say so.
seen="$(gio mime inode/directory 2>/dev/null | head -n1 || true)"
case "$seen" in
    *"$APP_ID.desktop"*)
        echo "Note: no explicit folder handler is set, so GIO now picks Astrolabe for folders."
        echo "  Pin another with: xdg-mime default org.gnome.Nautilus.desktop inode/directory" ;;
    *) echo "The default folder handler is unchanged; set-default.sh (mise run set-default) makes it Astrolabe." ;;
esac
case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) echo "Note: $BIN_DIR is not on your PATH — add it to launch 'astrolabe' from a terminal." ;;
esac
