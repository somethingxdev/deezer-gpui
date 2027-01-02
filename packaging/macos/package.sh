#!/bin/bash
set -euo pipefail

version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["packages"][0]["version"])')
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/disk/Reezer.app"
icons="$stage/Reezer.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
install -m 755 target/release/reezer "$app/Contents/MacOS/reezer"
lipo "$app/Contents/MacOS/reezer" -verify_arch arm64
for size in 16 32 128 256 512; do
  sips -Z "$size" assets/app-icon.png --out "$icons/icon_${size}x${size}.png" >/dev/null
  sips -Z "$((size * 2))" assets/app-icon.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Reezer.icns"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Reezer</string>
  <key>CFBundleIdentifier</key><string>io.github.somethingxdev.reezer</string>
  <key>CFBundleExecutable</key><string>reezer</string>
  <key>CFBundleIconFile</key><string>Reezer.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>${MACOSX_DEPLOYMENT_TARGET:-12.0}</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
plutil -lint "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$stage/disk/Applications"
hdiutil create -volname Reezer -srcfolder "$stage/disk" -format UDZO -ov Reezer-macos-arm64.dmg
hdiutil verify Reezer-macos-arm64.dmg
