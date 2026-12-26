#!/bin/bash
set -euo pipefail
VIEWER_ROOT="$(cd "$(dirname "$0")" && pwd)"
OUT="${DPS_VIEWER_OUTPUT_DIR:-$VIEWER_ROOT/../build/viewer}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
STAGING="$(mktemp -d "$OUT/.viewer-build.XXXXXX")"
trap '/bin/rm -rf "$STAGING"' EXIT
APP="$STAGING/Arknights DPS Viewer.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
/bin/cp "$VIEWER_ROOT/../operator-names.json" "$VIEWER_ROOT/../THIRD-PARTY-NOTICES.txt" "$APP/Contents/Resources/"
/usr/bin/xcrun swiftc -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework UniformTypeIdentifiers \
    "$VIEWER_ROOT/../DamageModel.swift" "$VIEWER_ROOT/ReplayDocument.swift" "$VIEWER_ROOT/ReplayApp.swift" \
    "$VIEWER_ROOT/ReplayTests.swift" "$VIEWER_ROOT/main.swift" -o "$APP/Contents/MacOS/DPSViewer"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.arknights.dpsviewer</string>
<key>CFBundleName</key><string>Arknights DPS Viewer</string>
<key>CFBundleDisplayName</key><string>明日方舟 DPS 记录</string>
<key>CFBundleExecutable</key><string>DPSViewer</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeName</key><string>DPS JSONL Capture</string>
<key>CFBundleTypeRole</key><string>Viewer</string>
<key>LSHandlerRank</key><string>Alternate</string>
<key>LSItemContentTypes</key><array><string>local.arknights.capture-jsonl</string></array>
</dict></array>
<key>UTImportedTypeDeclarations</key><array><dict>
<key>UTTypeIdentifier</key><string>local.arknights.capture-jsonl</string>
<key>UTTypeConformsTo</key><array><string>public.plain-text</string></array>
<key>UTTypeDescription</key><string>DPS JSONL Capture</string>
<key>UTTypeTagSpecification</key><dict><key>public.filename-extension</key><array><string>jsonl</string></array></dict>
</dict></array>
</dict></plist>
PLIST
/usr/bin/codesign --force --sign - --timestamp=none "$APP"
/usr/bin/codesign --verify --deep --strict "$APP"
"$APP/Contents/MacOS/DPSViewer" --self-test
if [ -e "$OUT/Arknights DPS Viewer.app" ]; then
    /bin/mv "$OUT/Arknights DPS Viewer.app" "$OUT/Previous-Viewer-$(/usr/bin/uuidgen).app"
fi
/bin/mv "$APP" "$OUT/Arknights DPS Viewer.app"
/usr/bin/ditto -c -k --sequesterRsrc --keepParent "$OUT/Arknights DPS Viewer.app" "$STAGING/Arknights-DPS-Viewer-macos.zip"
/bin/mv "$STAGING/Arknights-DPS-Viewer-macos.zip" "$OUT/Arknights-DPS-Viewer-macos.zip"
printf '%s\n' "$OUT/Arknights DPS Viewer.app"
