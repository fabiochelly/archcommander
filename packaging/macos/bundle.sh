#!/bin/sh
# Builds dist/archcommander-VERSION-macos-universal.dmg (Apple Silicon and Intel), and its checksum.
# On a Mac, with the two Rust targets and rsvg-convert (brew install librsvg).
set -eu
cd "$(dirname "$0")/../.."
export MACOSX_DEPLOYMENT_TARGET=11.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
name=archcommander-$version-macos-universal
target=${CARGO_TARGET_DIR:-target}
for t in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --target $t
done
stage=dist/$name
app=$stage/ArchCommander.app/Contents
rm -rf "$stage"
mkdir -p "$app/MacOS" "$app/Resources"
lipo -create "$target"/*-apple-darwin/release/archcommander -output "$app/MacOS/archcommander"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Info.plist"
icons=$(mktemp -d)/archcommander.iconset
mkdir "$icons"
for s in 16 32 128 256 512; do
    rsvg-convert -w $s -h $s assets/logo/archcommander.svg -o "$icons/icon_${s}x${s}.png"
    rsvg-convert -w $((s * 2)) -h $((s * 2)) assets/logo/archcommander.svg -o "$icons/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$icons" -o "$app/Resources/archcommander.icns"
cp LICENSE assets/icons/LICENCES.md assets/fonts/*LICENSE.txt "$app/Resources/"
# The licenses of the libraries compiled into the program, which ask to be passed on.
cargo tree --locked --target aarch64-apple-darwin --edges normal --prefix none --no-dedupe --format '{p}|{l}' | sed 's/ (.*)|/|/' | sort -u | while IFS='|' read -r crate license; do
    printf '\n======== %s: %s\n\n' "$crate" "$license"
    dir=$(echo "$crate" | sed 's/ v/-/')
    cat "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$dir"/[Ll][Ii][Cc][Ee][Nn][CcSs][Ee]* "crates/${crate%% *}"/LICENSE* 2>/dev/null || true
done > "$app/Resources/THIRD-PARTY.txt"
# "Ad hoc" signature: enough for Apple Silicon to run it, but macOS asks for a confirmation.
codesign --force --sign - "$stage/ArchCommander.app"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname ArchCommander -srcfolder "$stage" -ov -format UDZO "dist/$name.dmg"
(cd dist && shasum -a 256 "$name.dmg" > "$name.dmg.sha256")
echo "dist/$name.dmg"
