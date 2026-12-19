#!/usr/bin/env bash
# Usage: package.sh <version>. Expects release builds for both architectures, writes to dist/.
set -euo pipefail
version=$1
work=$(mktemp -d) app=$work/image/ffs.app
mkdir -p dist "$app/Contents/MacOS" "$app/Contents/Resources" "$work/ffs.iconset"
lipo -create -output "$app/Contents/MacOS/ffs" target/{aarch64,x86_64}-apple-darwin/release/ffs
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
for size in 16 32 128 256 512; do
    sips -z $size $size assets/icon/ffs-1024.png --out "$work/ffs.iconset/icon_${size}x$size.png" > /dev/null
    sips -z $((size * 2)) $((size * 2)) assets/icon/ffs-1024.png --out "$work/ffs.iconset/icon_${size}x$size@2x.png" > /dev/null
done
iconutil -c icns -o "$app/Contents/Resources/ffs.icns" "$work/ffs.iconset"
codesign --force --sign - "$app"
ln -s /Applications "$work/image/Applications"
hdiutil create -volname ffs -srcfolder "$work/image" -ov -format UDZO "dist/ffs-$version-macos.dmg"
