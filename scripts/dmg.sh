#!/bin/bash
# Build a local, ad-hoc signed test image. No developer identity or notarization.
set -euo pipefail
cd "$(dirname "$0")/.."
app="target/release/bundle/macos/IrisDesk.app"
output="${1:-target/release/bundle/IrisDesk-$(uname -m).dmg}"
test -d "$app"
if [[ -e "$output" ]]; then
    echo "Choose a new output path. $output already exists." >&2
    exit 1
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/IrisDesk.app"
program="$stage/IrisDesk.app"
codesign --force --sign - --timestamp=none "$program/Contents/Frameworks/libiris_native.dylib"
codesign --force --sign - --timestamp=none "$program"
codesign --verify --deep --strict --verbose "$program"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -format UDZO -fs HFS+ -volname IrisDesk -srcfolder "$stage" "$output"
hdiutil verify "$output"
