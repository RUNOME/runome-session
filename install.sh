#!/bin/sh
# Installs or removes rnome-session after it was built with "cargo build --release".
set -eu
cd "$(dirname "$0")"
built=${CARGO_TARGET_DIR:-target}/release
# Packages set DESTDIR to collect the files in a folder.
root=${DESTDIR:-}
files="\
755 $built/rnome-session /usr/bin/rnome-session
644 data/rnome.desktop /usr/share/wayland-sessions/rnome.desktop
644 data/rnome-session.target /usr/lib/systemd/user/rnome-session.target
644 data/rnome-portals.conf /usr/share/xdg-desktop-portal/rnome-portals.conf"

case ${1:-install} in
install)
    echo "$files" | while read -r _ source _; do
        [ -f "$source" ] || { echo "$source is missing, run 'cargo build --release' first" >&2; exit 1; }
    done
    echo "$files" | while read -r mode source place; do
        install -Dm"$mode" "$source" "$root$place"
    done
    ;;
remove)
    echo "$files" | while read -r _ _ place; do
        rm -f "$root$place"
    done
    ;;
*)
    echo "usage: ./install.sh [install|remove]" >&2
    exit 2
    ;;
esac
