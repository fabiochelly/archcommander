#!/bin/sh
# Adds ArchCommander to the application launcher (current user).
# From the sources, the launcher points to target/release: every build is picked up.
# From a downloaded archive, the program is copied to ~/.local/bin.
#   ./install.sh            installs or updates
#   ./install.sh --remove   removes the launcher, the icon and the copied program
set -eu
root=$(dirname "$(readlink -f "$0")")
data=${XDG_DATA_HOME:-$HOME/.local/share}
launcher=$data/applications/archcommander.desktop
icons=$data/icons/hicolor
svg=$root/assets/logo/archcommander.svg
copy=$HOME/.local/bin/archcommander
sizes="16 32 48 64 128 256 512"

case "${1:-}" in
--remove | --retirer)
    # Only a copy made by this script: the launcher points to it.
    if [ -f "$launcher" ] && grep -qF "Exec=\"$copy\"" "$launcher"; then rm -f -- "$copy"; fi
    rm -f -- "$launcher" "$icons/scalable/apps/archcommander.svg"
    for s in $sizes; do rm -f -- "$icons/${s}x$s/apps/archcommander.png"; done
    ;;
"")
    if [ -f "$root/Cargo.toml" ]; then
        exe=$root/target/release/archcommander
        [ -x "$exe" ] || cargo build --release --locked --manifest-path "$root/Cargo.toml"
    else
        exe=$copy
        install -Dm755 "$root/archcommander" "$exe"
    fi
    install -Dm644 "$svg" "$icons/scalable/apps/archcommander.svg"
    if command -v rsvg-convert >/dev/null; then
        for s in $sizes; do
            mkdir -p "$icons/${s}x$s/apps"
            rsvg-convert -w "$s" -h "$s" "$svg" -o "$icons/${s}x$s/apps/archcommander.png"
        done
    fi
    mkdir -p "$data/applications"
    sed "s|^Exec=archcommander|Exec=\"$exe\"|" "$root/archcommander.desktop" > "$launcher"
    echo "Installed: $exe"
    ;;
*)
    echo "usage: ./install.sh [--remove]" >&2
    exit 2
    ;;
esac
# Desktop caches, when these tools exist.
command -v update-desktop-database >/dev/null && update-desktop-database -q "$data/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -qtf "$icons" || true
