#!/bin/sh
# Ajoute Arch Commander au lanceur d'applications (utilisateur courant).
# Le lanceur pointe sur target/release : chaque compilation est prise en compte.
#   ./install.sh            installe ou met à jour
#   ./install.sh --retirer  enlève le lanceur et l'icône
set -eu
racine=$(dirname "$(readlink -f "$0")")
donnees=${XDG_DATA_HOME:-$HOME/.local/share}
lanceur=$donnees/applications/archcommander.desktop
icones=$donnees/icons/hicolor
svg=$racine/assets/logo/archcommander.svg
tailles="16 32 48 64 128 256 512"

if [ "${1:-}" = --retirer ]; then
    rm -f -- "$lanceur" "$icones/scalable/apps/archcommander.svg"
    for t in $tailles; do rm -f -- "$icones/${t}x$t/apps/archcommander.png"; done
else
    exe=$racine/target/release/archcommander
    [ -x "$exe" ] || cargo build --release --manifest-path "$racine/Cargo.toml"
    install -Dm644 "$svg" "$icones/scalable/apps/archcommander.svg"
    if command -v rsvg-convert >/dev/null; then
        for t in $tailles; do
            mkdir -p "$icones/${t}x$t/apps"
            rsvg-convert -w "$t" -h "$t" "$svg" -o "$icones/${t}x$t/apps/archcommander.png"
        done
    fi
    mkdir -p "$donnees/applications"
    sed "s|^Exec=archcommander|Exec=\"$exe\"|" "$racine/archcommander.desktop" > "$lanceur"
fi
# Caches du bureau, quand ces outils existent.
command -v update-desktop-database >/dev/null && update-desktop-database -q "$donnees/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -qtf "$icones" || true
