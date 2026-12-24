#!/bin/sh
# Compile si nécessaire, puis lance ArchCommander.
#   ./run.sh [GAUCHE] [DROITE]
set -e
racine=$(dirname "$(readlink -f "$0")")
# --manifest-path : on reste dans le dossier courant, les chemins relatifs marchent.
cargo build --release --quiet --manifest-path "$racine/Cargo.toml"
exec "$racine/target/release/archcommander" "$@"
