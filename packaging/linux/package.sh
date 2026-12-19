#!/usr/bin/env bash
# Usage: package.sh <version>. Expects target/release/ffs, writes to dist/.
set -euo pipefail
version=$1 arch=$(uname -m)
mkdir -p dist
tar -C target/release -czf "dist/ffs-$version-linux-$arch.tar.gz" ffs

cargo install cargo-deb --locked --version 3.6.0
cargo deb --no-build --output "dist/ffs-$version-linux-$arch.deb"

app=$(mktemp -d)/ffs.AppDir
mkdir -p "$app/usr/bin"
cp target/release/ffs "$app/usr/bin/"
cp packaging/linux/ffs.desktop "$app/"
cp assets/icon/ffs-256.png "$app/ffs.png"
ln -s usr/bin/ffs "$app/AppRun"
tool=$(mktemp)
curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-$arch.AppImage"
chmod +x "$tool"
ARCH=$arch "$tool" --appimage-extract-and-run "$app" "dist/ffs-$version-linux-$arch.AppImage"
