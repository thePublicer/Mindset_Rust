#!/bin/sh
# Build dist/mindset-<version>-linux-<arch>.tar.gz and, where dpkg-deb is
# installed, a .deb. Build needs the ALSA, udev and X11 development packages.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
name=mindset-$version-linux-$arch
cargo build --release -p mindset-emu

dir=dist/$name
rm -rf "$dir"
mkdir -p "$dir"
install -m755 target/release/mindset packaging/install.sh "$dir"
strip "$dir/mindset"
install -m644 packaging/mindset.desktop packaging/README.txt LICENSE "$dir"
install -m644 packaging/icon-256.png "$dir/mindset.png"
tar -C dist -czf "dist/$name.tar.gz" "$name"
echo "dist/$name.tar.gz"

if command -v dpkg-deb > /dev/null; then
    deb=$(mktemp -d)
    chmod 755 "$deb"
    install -Dm755 "$dir/mindset" "$deb/usr/bin/mindset"
    install -Dm644 "$dir/mindset.desktop" "$deb/usr/share/applications/mindset.desktop"
    install -Dm644 "$dir/mindset.png" "$deb/usr/share/icons/hicolor/256x256/apps/mindset.png"
    install -Dm644 LICENSE "$deb/usr/share/doc/mindset/copyright"
    mkdir -p "$deb/DEBIAN"
    cat > "$deb/DEBIAN/control" <<EOF
Package: mindset
Version: $version
Architecture: $(dpkg --print-architecture)
Maintainer: Mindset_Rust <https://github.com/thePublicer/Mindset_Rust>
Section: otherosfs
Priority: optional
Depends: libc6, libasound2 | libasound2t64, libudev1, libx11-6, libxcursor1
Description: Emulator of the 1984 Mindset computer
 Needs a system ROM dump (boot.rom), which is not included.
EOF
    dpkg-deb --root-owner-group --build "$deb" "dist/$name.deb"
    rm -rf "$deb"
fi
