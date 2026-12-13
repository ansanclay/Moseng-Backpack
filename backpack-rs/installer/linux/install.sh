#!/bin/sh
# Moseng's Backpack for Linux — installs for the current user (no root):
#
#   ~/.local/bin/moseng-backpack                                  the app
#   ~/.local/share/applications/moseng-backpack.desktop           app menu entry
#   ~/.local/share/icons/hicolor/256x256/apps/moseng-backpack.png its icon
#
#   ./install.sh               install (or update) from this folder
#   ./install.sh --uninstall   remove those three files
#
# The app updates itself in place (it can write ~/.local/bin). Settings, the
# layout, sidecars and previews live elsewhere (~/.moseng_backpack, the
# library), so installing, updating and uninstalling never touch them.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin="$HOME/.local/bin/moseng-backpack"
desktop="$data/applications/moseng-backpack.desktop"
icon="$data/icons/hicolor/256x256/apps/moseng-backpack.png"

refresh() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin" "$bin.old"* "$bin.download" "$desktop" "$icon"
    refresh
    echo "Moseng's Backpack removed."
    exit 0
fi

mkdir -p "$(dirname "$bin")" "$(dirname "$desktop")" "$(dirname "$icon")"
# Through a temporary name, so a running copy keeps its file.
cp "$here/moseng-backpack" "$bin.download"
chmod 755 "$bin.download"
mv -f "$bin.download" "$bin"
cp "$here/moseng-backpack.png" "$icon"
sed "s|^Exec=.*|Exec=\"$bin\" %F|" "$here/moseng-backpack.desktop" > "$desktop"
refresh
echo "Moseng's Backpack installed: $bin"
echo "Start it from the app menu, or run: moseng-backpack"
