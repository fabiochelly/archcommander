#!/bin/sh
# Libère la place prise par les compilations, sans ralentir ./run.sh.
#   ./clean.sh       nettoie
#   ./clean.sh -n    montre seulement ce qui serait supprimé
#
# Gardé    : target/release, c'est-à-dire le binaire principal et toutes les
#            dépendances déjà compilées dont ./run.sh se sert.
# Supprimé : les autres profils (debug : tests et vérifications ; quick :
#            essais). Le prochain « cargo test » recompilera ses dépendances.
set -eu
racine=$(dirname "$(readlink -f "$0")")
cible=$racine/target

essai=
case "${1:-}" in
    "") ;;
    -n) essai=1 ;;
    *) sed -n '2,4s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac

taille() { du -sh "$1" | cut -f1; }

[ -d "$cible" ] || { echo "Rien à nettoyer."; exit 0; }
echo "Avant : $(taille "$cible")"

# Seulement ces noms-là : rien d'autre dans target n'est touché.
for d in debug quick tmp; do
    d=$cible/$d
    [ -d "$d" ] && [ ! -L "$d" ] || continue
    if [ -n "$essai" ]; then
        echo "  à supprimer : target/${d##*/} ($(taille "$d"))"
        continue
    fi
    # Cargo tient un de ces verrous pendant qu'il compile : on ne lui retire rien.
    occupe=
    for v in "$d"/.cargo-*lock; do
        [ -e "$v" ] || continue
        flock -n "$v" true || occupe=1
    done
    if [ -n "$occupe" ]; then
        echo "  ignoré : target/${d##*/}, une compilation est en cours"
        continue
    fi
    t=$(taille "$d")
    rm -rf -- "$d"
    echo "  supprimé : target/${d##*/} ($t)"
done

[ -n "$essai" ] || echo "Après : $(taille "$cible")"
