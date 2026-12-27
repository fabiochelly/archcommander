#!/bin/sh
# Brings the template and every .po file up to date with the sources, then checks them.
# Needs gettext. New or changed texts are left empty or marked "fuzzy", to be translated.
set -eu
cd "$(dirname "$0")/.."
cargo run --quiet --package i18n --bin pot
for f in lang/*.po; do
    msgmerge --quiet --update --backup=none --no-wrap "$f" lang/archcommander.pot
    printf '%s: ' "$f"
    msgfmt --check-format --check-domain --statistics --output-file=/dev/null "$f"
done
