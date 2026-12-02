#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Remove a standalone install done by dist/install.sh (same PREFIX).
set -euo pipefail

APP_ID="dev.wopperer.Astrolabe"
PREFIX="${PREFIX:-$HOME/.local}"
HICOLOR="$PREFIX/share/icons/hicolor"

# Hand folders and "Show in folder" back first, if set-default.sh gave them to
# Astrolabe — else they'd point at the binary removed below. A no-op otherwise.
here="$(cd "$(dirname "$0")" && pwd)"
[ -x "$here/unset-default.sh" ] && "$here/unset-default.sh"

rm -fv "$PREFIX/bin/astrolabe" \
       "$PREFIX/share/applications/$APP_ID.desktop"

# Icon: the PNG in every hicolor bucket, plus the scalable SVG older installs left.
for s in 512 256 128 64 48; do
    rm -fv "$HICOLOR/${s}x${s}/apps/$APP_ID.png"
done
rm -fv "$HICOLOR/scalable/apps/$APP_ID.svg"

# Symbolic mark across its size buckets.
for d in 16x16 24x24 32x32 scalable; do
    rm -fv "$HICOLOR/$d/apps/$APP_ID-symbolic.svg"
done

command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true

echo "Uninstalled Astrolabe."
