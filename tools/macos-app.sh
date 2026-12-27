#!/bin/sh
# Builds piggyterm.app and zips it with the licenses. Runs on macOS, from the project folder.
set -eu

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=target/macos
app=$out/files/piggyterm.app
rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out/icon.iconset"

cargo build --release --locked
cp target/release/piggyterm "$app/Contents/MacOS/"

for size in 16 32 128 256; do
    sips -z $size $size assets/icon.png --out "$out/icon.iconset/icon_${size}x${size}.png" >/dev/null
done
cp "$out/icon.iconset/icon_32x32.png" "$out/icon.iconset/icon_16x16@2x.png"
cp "$out/icon.iconset/icon_256x256.png" "$out/icon.iconset/icon_128x128@2x.png"
iconutil -c icns "$out/icon.iconset" -o "$app/Contents/Resources/icon.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>piggyterm</string>
    <key>CFBundleIdentifier</key><string>io.github.ing-barbiz.piggyterm</string>
    <key>CFBundleExecutable</key><string>piggyterm</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>To connect to the servers and devices of your sessions.</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"

# Signed without an identity, which Apple Silicon requires. It does not avoid the warning on the first start.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

cp LICENSE "$out/files/"
python3 tools/licenses.py "$out/files/THIRD-PARTY-LICENSES.txt" aarch64-apple-darwin
ditto -c -k "$out/files" "$out/piggyterm-$version-macos-arm64.zip"
