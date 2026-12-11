#!/bin/bash
set -euo pipefail
BUILD_ROOT="$(cd "$(dirname "$0")" && pwd)"
OUT="${DPS_OUTPUT_DIR:-$BUILD_ROOT/build/live}"
DPS_DEFAULT_READER="$HOME/Applications/Arknights Damage Collector.app/Contents/Resources/MacOSRuntime/Payload/DamageCollector"
if [[ ! -f "$DPS_DEFAULT_READER" ]]; then
    DPS_DEFAULT_READER="$BUILD_ROOT/build/next/Arknights DPS.app/Contents/Resources/Payload/DamageCollector"
fi
EXISTING_READER="${DPS_EXISTING_COLLECTOR:-$DPS_DEFAULT_READER}"
EXISTING_GAME="$HOME/Library/Application Support/ArknightsDamageCollector/Game/ArknightsDamage.app"
mkdir -p "$OUT"
STAGING="$(/usr/bin/mktemp -d "$OUT/.build.XXXXXX")"
trap '/bin/rm -rf "$STAGING"' EXIT
APP="$STAGING/Arknights DPS.app"
PAYLOAD="$APP/Contents/Resources/Payload"
mkdir -p "$PAYLOAD" "$APP/Contents/MacOS"
# Verify and copy an existing collector byte-for-byte. Never compile or sign it.
/usr/bin/python3 - "$EXISTING_GAME" "$EXISTING_READER" "$APP/Contents/Resources" <<'PY'
import hashlib,json,pathlib,plistlib,shutil,subprocess,sys
app,reader,resources=map(pathlib.Path,sys.argv[1:])
if not app.is_dir() or not reader.is_file():
    raise SystemExit('An existing verified game copy and collector are required. This build does not prepare them.')
for item in (app,reader):
    subprocess.run(['/usr/bin/codesign','--verify','--deep','--strict',str(item)],check=True)
plist=plistlib.loads((app/'Info.plist').read_bytes())
if plist['CFBundleIdentifier']!='local.arknights.damageprobe.catalyst.20261207' or plist['CFBundleShortVersionString']!='2.8.01':
    raise SystemExit('Unsupported existing client')
def digest(p): return hashlib.sha256(p.read_bytes()).hexdigest()
manifest={'clientIdentifier':plist['CFBundleIdentifier'],'clientVersion':plist['CFBundleShortVersionString'],
          'launcherSHA256':digest(app/'Arknights'),'collectorSHA256':digest(reader)}
shutil.copy2(reader,resources/'Payload/DamageCollector')
(resources/'existing-runtime.json').write_text(json.dumps(manifest,indent=2)+'\n')
PY
/bin/cp "$BUILD_ROOT/operator-names.json" "$BUILD_ROOT/THIRD-PARTY-NOTICES.txt" "$APP/Contents/Resources/"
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
# Sign only this GUI bundle. The nested, previously signed collector is unchanged.
/usr/bin/codesign --force --sign - --timestamp=none "$APP"
/usr/bin/codesign --verify --deep --strict "$APP"
/usr/bin/cmp "$EXISTING_READER" "$PAYLOAD/DamageCollector"
"$APP/Contents/MacOS/ArknightsDPS" --self-test
"$APP/Contents/MacOS/ArknightsDPS" --check-existing
bash "$BUILD_ROOT/ui-tests/run.sh"
if [[ -e "$OUT/Arknights DPS.app" ]]; then
    /bin/mv "$OUT/Arknights DPS.app" "$OUT/Arknights DPS.previous.$(/bin/date +%s).app"
fi
/bin/mv "$APP" "$OUT/Arknights DPS.app"
printf '%s\n' "$OUT/Arknights DPS.app"
