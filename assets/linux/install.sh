#!/bin/sh
# Install rlogg for the current user (no root needed):
#   binary        -> ~/.local/bin/rlogg
#   menu entry    -> ~/.local/share/applications/rlogg.desktop
#   icons         -> ~/.local/share/icons/hicolor/*/apps/rlogg.*
#
#   ./install.sh             install (menu entry)
#   ./install.sh --desktop   install and also put an icon on the desktop
#   ./install.sh --uninstall remove everything again
set -eu

here=$(cd "$(dirname "$0")" && pwd)
bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
apps_dir="$data_dir/applications"
meta_dir="$data_dir/metainfo"
icons_dir="$data_dir/icons/hicolor"
desktop_dir=$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")
sizes="16 24 32 48 64 128 256 512"

refresh() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$apps_dir" || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$icons_dir" || true
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin_dir/rlogg" "$apps_dir/rlogg.desktop" "$desktop_dir/rlogg.desktop"
    rm -f "$meta_dir/io.github.saschiwy.rlogg.metainfo.xml"
    rm -f "$icons_dir/scalable/apps/rlogg.svg"
    for s in $sizes; do rm -f "$icons_dir/${s}x${s}/apps/rlogg.png"; done
    refresh
    echo "rlogg removed (settings in ~/.config/rlogg are kept)"
    exit 0
fi

mkdir -p "$bin_dir" "$apps_dir" "$meta_dir" "$icons_dir/scalable/apps"
install -m 644 "$here/io.github.saschiwy.rlogg.metainfo.xml" "$meta_dir/"
install -m 755 "$here/rlogg" "$bin_dir/rlogg"
install -m 644 "$here/icons/rlogg.svg" "$icons_dir/scalable/apps/rlogg.svg"
for s in $sizes; do
    mkdir -p "$icons_dir/${s}x${s}/apps"
    install -m 644 "$here/icons/rlogg-$s.png" "$icons_dir/${s}x${s}/apps/rlogg.png"
done
# absolute path: ~/.local/bin is not always on the PATH of the desktop session
sed "s|^Exec=rlogg|Exec=$bin_dir/rlogg|" "$here/rlogg.desktop" > "$apps_dir/rlogg.desktop"
chmod 644 "$apps_dir/rlogg.desktop"

if [ "${1:-}" = "--desktop" ]; then
    mkdir -p "$desktop_dir"
    install -m 755 "$apps_dir/rlogg.desktop" "$desktop_dir/rlogg.desktop"
    # GNOME/Nautilus desktops only launch "trusted" launchers
    command -v gio >/dev/null 2>&1 && gio set "$desktop_dir/rlogg.desktop" metadata::trusted true 2>/dev/null || true
fi
refresh
echo "rlogg installed to $bin_dir/rlogg"
case ":$PATH:" in *":$bin_dir:"*) ;; *) echo "note: $bin_dir is not on your PATH (the menu entry works anyway)";; esac
