#!/bin/sh
# Builds target/release/Ruche.app from the release binary: Info.plist, icon,
# signature. Everything stays under target/; nothing is installed.
#
# Usage: scripts/bundle.sh
set -eu
cd "$(dirname "$0")/.."

cargo build --release

app=target/release/Ruche.app
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)

# Assembled in place: files of a previous build are overwritten.
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Except the binary: Ruche may be running from it, and macOS kills a process
# whose signed file changes under it. Removed first, it stays whole for it.
rm -f "$app/Contents/MacOS/ruche"
cp target/release/ruche "$app/Contents/MacOS/ruche"

# The icon, in every size macOS asks for, from the one source image.
iconset=target/release/Ruche.iconset
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "$size" "$size" assets/icon/icon.png \
        --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "$double" "$double" assets/icon/icon.png \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil --convert icns --output "$app/Contents/Resources/Ruche.icns" "$iconset"

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Ruche</string>
    <key>CFBundleDisplayName</key>
    <string>Ruche</string>
    <key>CFBundleIdentifier</key>
    <string>dev.ruche.Ruche</string>
    <key>CFBundleExecutable</key>
    <string>ruche</string>
    <key>CFBundleIconFile</key>
    <string>Ruche</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null

# macOS ties permissions (screen recording, notifications) to the signature.
# An ad-hoc one changes with every build, which loses them; a certificate does
# not. To use one, give its name, as `security find-identity -v -p codesigning`
# lists it: `git config ruche.signIdentity "Apple Development: …"`.
identity=$(git config ruche.signIdentity || echo -)
codesign --force --sign "$identity" "$app"

# The bundle is rebuilt in place, so its own date does not move; macOS keys
# its icon cache on it and would keep showing the previous icon.
touch "$app"

echo "Built $app (version $version)"
