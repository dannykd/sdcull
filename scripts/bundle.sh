#!/usr/bin/env bash
# Build SDCull.app: release binary + icon + Info.plist, ad-hoc signed.
#
#   scripts/bundle.sh             # builds dist/SDCull.app
#   scripts/bundle.sh --install   # ...and copies it to /Applications
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
APP="$ROOT/dist/SDCull.app"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
WORK="$ROOT/target/bundle"

echo "› Building release binary…"
cargo build --release --bin sdcull

echo "› Rendering icon…"
# Rune's headless renderer ships in debug builds, so the icon drawer runs as a debug binary.
cargo build --bin make_icon
rm -rf "$WORK" && mkdir -p "$WORK/AppIcon.iconset"
"$ROOT/target/debug/make_icon" --snap "$WORK/icon_1024.png" --size 1024x1024 --scale 1 --settle >/dev/null 2>&1
for size in 16 32 128 256 512; do
  sips -z $size $size "$WORK/icon_1024.png" --out "$WORK/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$WORK/icon_1024.png" --out "$WORK/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$WORK/AppIcon.iconset" -o "$WORK/AppIcon.icns"

echo "› Assembling SDCull.app…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/target/release/sdcull" "$APP/Contents/MacOS/SDCull"
cp "$WORK/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>SDCull</string>
  <key>CFBundleDisplayName</key><string>SDCull</string>
  <key>CFBundleIdentifier</key><string>dev.sdcull.SDCull</string>
  <key>CFBundleExecutable</key><string>SDCull</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.photography</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
  <key>NSRemovableVolumesUsageDescription</key><string>SDCull reads photos from your camera's SD card.</string>
</dict>
</plist>
PLIST

echo "› Signing (ad-hoc)…"
codesign --force --deep --sign - "$APP"

if [[ "${1:-}" == "--install" ]]; then
  echo "› Installing to /Applications…"
  rm -rf "/Applications/SDCull.app"
  cp -R "$APP" "/Applications/SDCull.app"
  touch "/Applications/SDCull.app"
  echo "✓ Installed /Applications/SDCull.app"
else
  echo "✓ Built $APP"
fi
