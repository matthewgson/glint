#!/usr/bin/env bash
# Build Glint.app (release, ad-hoc signed) into target/Glint.app.
#   scripts/bundle.sh            # build the bundle
#   scripts/bundle.sh --install  # ...and copy it to ~/Applications
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
cargo build --release --locked -p glint-app

APP=target/Glint.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/glint "$APP/Contents/MacOS/glint"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Glint</string>
  <key>CFBundleDisplayName</key><string>Glint</string>
  <key>CFBundleIdentifier</key><string>app.glint.Glint</string>
  <key>CFBundleExecutable</key><string>glint</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Glint runs system commands such as Empty Trash, Restart and Toggle Dark Mode.</string>
</dict>
</plist>
PLIST

# Sign with a stable identity when there is one ("Glint Code Signing" in the
# keychain, or GLINT_SIGN_IDENTITY): macOS then keeps Glint's Accessibility
# permission (paste, selected text) across updates. Ad hoc otherwise, which
# ties the permission to this exact build.
IDENTITY=${GLINT_SIGN_IDENTITY:-Glint Code Signing}
# (Self-signed is fine: macOS only needs the same certificate each time.)
if security find-identity -p codesigning 2>/dev/null | grep -q "\"$IDENTITY\""; then
  codesign --force --identifier app.glint.Glint --sign "$IDENTITY" "$APP" >/dev/null
else
  codesign --force --sign - "$APP" >/dev/null
fi
echo "Built $APP ($(du -sh "$APP" | cut -f1))"

if [[ "${1:-}" == "--install" ]]; then
  mkdir -p ~/Applications
  rm -rf ~/Applications/Glint.app
  cp -R "$APP" ~/Applications/
  echo "Installed to ~/Applications/Glint.app"
fi
