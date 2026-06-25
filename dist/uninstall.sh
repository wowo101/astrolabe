#!/usr/bin/env bash
# Remove a standalone install done by dist/install.sh (same PREFIX).
set -euo pipefail

APP_ID="dev.wopperer.SpaceExplorer"
PREFIX="${PREFIX:-$HOME/.local}"

rm -fv "$PREFIX/bin/space-explorer" \
       "$PREFIX/share/applications/$APP_ID.desktop" \
       "$PREFIX/share/icons/hicolor/scalable/apps/$APP_ID.svg"

command -v update-desktop-database >/dev/null 2>&1 && \
    update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true

echo "Uninstalled Space Explorer."
