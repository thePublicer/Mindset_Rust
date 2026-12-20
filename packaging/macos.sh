#!/bin/sh
# Build dist/Mindset.app and a zip of it.
#   packaging/macos.sh               for this Mac's processor
#   packaging/macos.sh --universal   for Apple silicon and Intel (needs both
#                                    Rust targets: rustup target add ...)
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export MACOSX_DEPLOYMENT_TARGET=11.0
app=dist/Mindset.app

if [ "${1:-}" = --universal ]; then
    arch=universal
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release -p mindset-emu --target $t
    done
else
    arch=$(uname -m)
    cargo build --release -p mindset-emu
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
if [ $arch = universal ]; then
    lipo -create -output "$app/Contents/MacOS/mindset" \
        target/aarch64-apple-darwin/release/mindset target/x86_64-apple-darwin/release/mindset
else
    cp target/release/mindset "$app/Contents/MacOS/mindset"
fi
strip -S "$app/Contents/MacOS/mindset"
cp LICENSE "$app/Contents/Resources/"
sed "s/@VERSION@/$version/" packaging/Info.plist > "$app/Contents/Info.plist"

icons=$(mktemp -d)/mindset.iconset
mkdir "$icons"
for n in 16 32 128 256 512; do
    sips -z $n $n packaging/icon.png --out "$icons/icon_${n}x$n.png" > /dev/null
    sips -z $((n * 2)) $((n * 2)) packaging/icon.png --out "$icons/icon_${n}x$n@2x.png" > /dev/null
done
iconutil -c icns -o "$app/Contents/Resources/mindset.icns" "$icons"
rm -rf "$(dirname "$icons")"

# Ad-hoc signature: needed to run on Apple silicon, not a notarization.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

zip=dist/mindset-$version-macos-$arch.zip
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
echo "$app"
echo "$zip"
