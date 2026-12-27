#!/bin/sh
# Builds the archive to download: dist/archcommander-VERSION-linux-ARCH.tar.gz, and its checksum.
# To run on many systems, run it on an old one: the release workflow uses Ubuntu 22.04.
set -eu
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name=archcommander-$version-linux-$(uname -m)
cargo build --release --locked
target=${CARGO_TARGET_DIR:-target}
rm -rf "dist/$name"
mkdir -p "dist/$name/assets/logo" "dist/$name/assets/icons" "dist/$name/assets/fonts"
cp "$target/release/archcommander" install.sh archcommander.desktop README.md README.fr.md README.es.md "dist/$name/"
cp assets/logo/archcommander.svg "dist/$name/assets/logo/"
cp assets/icons/LICENCES.md "dist/$name/assets/icons/"
cp assets/fonts/*LICENSE.txt "dist/$name/assets/fonts/"
cp LICENSE "dist/$name/"
# The licenses of the libraries compiled into the program, which ask to be passed on.
cargo tree --locked --edges normal --prefix none --no-dedupe --format '{p}|{l}' | sed 's/ (.*)|/|/' | sort -u | while IFS='|' read -r crate license; do
    printf '\n======== %s: %s\n\n' "$crate" "$license"
    dir=$(echo "$crate" | sed 's/ v/-/')
    cat "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$dir"/[Ll][Ii][Cc][Ee][Nn][CcSs][Ee]* "crates/${crate%% *}"/LICENSE* 2>/dev/null || true
done > "dist/$name/THIRD-PARTY.txt"
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "dist/$name.tar.gz"
