#!/bin/bash
set -euo pipefail
BUILD_ROOT="$(cd "$(dirname "$0")" && pwd)"
OUT="${DPS_OUTPUT_DIR:-$BUILD_ROOT/build/live}"
if [[ -n "${DPS_EXISTING_COLLECTOR:-}" ]]; then
    echo 'A standalone collector cannot be packaged. Use DPS_EXISTING_RESOURCES with a verified manifest.' >&2
    exit 1
fi
mkdir -p "$OUT"
STAGING="$(/usr/bin/mktemp -d "$OUT/.build.XXXXXX")"
trap '/bin/rm -rf "$STAGING"' EXIT
APP="$STAGING/Arknights DPS.app"
PAYLOAD="$APP/Contents/Resources/Payload"
mkdir -p "$PAYLOAD" "$APP/Contents/MacOS"
# Always use the same current, read-only build as the Tauri app.
/usr/bin/python3 "$BUILD_ROOT/package-runtime.py" "$BUILD_ROOT" "$APP/Contents/Resources"
/usr/bin/xcrun swiftc -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$BUILD_ROOT/LiveDiagnostic.swift" "$BUILD_ROOT/DamageModel.swift" "$BUILD_ROOT/CaptureRecorder.swift" "$BUILD_ROOT/InstanceLock.swift" \
  "$BUILD_ROOT/RuntimeSupport.swift" "$BUILD_ROOT/DPSApp.swift" "$BUILD_ROOT/LiveTests.swift" "$BUILD_ROOT/main.swift" \
  -o "$APP/Contents/MacOS/ArknightsDPS"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.arknights.damagecollector</string>
<key>CFBundleName</key><string>Arknights DPS</string>
<key>CFBundleDisplayName</key><string>明日方舟 DPS</string>
<key>CFBundleExecutable</key><string>ArknightsDPS</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.2.0</string>
<key>CFBundleVersion</key><string>2</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
# Sign only this GUI bundle. The shared packaging step verified the nested collector.
/usr/bin/codesign --force --sign - --timestamp=none "$APP"
/usr/bin/codesign --verify --deep --strict "$APP"
"$APP/Contents/MacOS/ArknightsDPS" --self-test
"$APP/Contents/MacOS/ArknightsDPS" --check-existing
bash "$BUILD_ROOT/ui-tests/run.sh"
if [[ -e "$OUT/Arknights DPS.app" ]]; then
    /bin/mv "$OUT/Arknights DPS.app" "$OUT/Arknights DPS.previous.$(/bin/date +%s).app"
fi
/bin/mv "$APP" "$OUT/Arknights DPS.app"
printf '%s\n' "$OUT/Arknights DPS.app"
