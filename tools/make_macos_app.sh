#!/usr/bin/env bash
# Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
# Builds "SOPHIE BASIC.app" and a .dmg around it, on macOS.
#
#   tools/make_macos_app.sh BINARY VERSION OUTDIR
#
# BINARY is a built `sophie` (normally the universal binary). Produces
# OUTDIR/SOPHIE BASIC.app and OUTDIR/sophie-basic-VERSION-macos.dmg.
# The app is ad-hoc signed (free, and required on Apple Silicon); it is
# not notarised, which needs a paid Apple Developer account.
set -euo pipefail

binary="$1"
version="$2"
out="$3"
root="$(cd "$(dirname "$0")/.." && pwd)"
app="$out/SOPHIE BASIC.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# Info.plist with the version filled in, checked by plutil.
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

cp "$binary" "$app/Contents/MacOS/sophie"
chmod 755 "$app/Contents/MacOS/sophie"

# Icon: every size macOS asks for, from the 1024 px master.
iconset="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$root/packaging/macos/AppIcon.png" \
    --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$root/packaging/macos/AppIcon.png" \
    --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

# Example programs and the BASIC library travel inside the app.
cp -R "$root/examples" "$root/lib" "$app/Contents/Resources/"
rm -f "$app/Contents/Resources/examples/"*.rs "$app/Contents/Resources/examples/"*.ld

# Ad-hoc signature over the whole bundle, then check it.
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app"

# Disk image: the app, an Applications shortcut to drag it onto, and
# the examples as an ordinary folder.
stage="$(mktemp -d)/SOPHIE BASIC"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
cp -R "$app/Contents/Resources/examples" "$stage/Examples"
dmg="$out/sophie-basic-$version-macos.dmg"
rm -f "$dmg"
hdiutil create -volname "SOPHIE BASIC" -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null
hdiutil verify "$dmg" >/dev/null
echo "built $app"
echo "built $dmg"
