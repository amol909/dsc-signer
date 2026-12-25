#!/bin/sh
# Makes "target/DSC Signer.app" for this Mac. The signature is local, so other Macs
# show a warning. A release for other people needs an Apple Developer ID.
set -eu
cd "$(dirname "$0")/.."

cargo build --release -p dsc-signer-app
version=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)
app="target/DSC Signer.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp app/icon/icon.icns "$app/Contents/Resources/icon.icns"
cp target/release/dsc-signer-app "$app/Contents/MacOS/DSC Signer"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>DSC Signer</string>
  <key>CFBundleIdentifier</key><string>in.dscsigner.app</string>
  <key>CFBundleExecutable</key><string>DSC Signer</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>PDF</string>
      <key>CFBundleTypeRole</key><string>Editor</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>com.adobe.pdf</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
plutil -lint -s "$app/Contents/Info.plist"
codesign --force --sign - "$app"
echo "$app"
