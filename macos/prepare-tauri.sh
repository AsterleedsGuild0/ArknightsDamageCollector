#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")" && pwd)"
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
    export PATH="$HOME/.bun/bin:$PATH"
fi
NATIVE_OUT="$MACOS_ROOT/build/tauri/MacOSRuntime"
mkdir -p "$NATIVE_OUT/Payload"
DEFAULTS_TMP="$(/usr/bin/mktemp "$NATIVE_OUT/.overlay-defaults.XXXXXX")"
trap '/bin/rm -f "$DEFAULTS_TMP"' EXIT
bun "$MACOS_ROOT/overlay-defaults.ts" > "$DEFAULTS_TMP"
/bin/mv "$DEFAULTS_TMP" "$NATIVE_OUT/overlay-defaults.json"
# Build the metrics reader with the existing reader's exact entitlements; never prepare the client.
/usr/bin/python3 - "$MACOS_ROOT" "$NATIVE_OUT" <<'PY'
import hashlib, json, os, pathlib, plistlib, shutil, subprocess, sys, tempfile
source, output = map(pathlib.Path, sys.argv[1:])
installed = pathlib.Path.home() / 'Applications/Arknights Damage Collector.app/Contents/Resources/MacOSRuntime'
if not installed.is_dir():
    installed = pathlib.Path.home() / 'Applications/Arknights DPS.app/Contents/Resources'
resources = pathlib.Path(os.environ.get('DPS_EXISTING_RESOURCES', str(installed)))
manifest = json.loads((resources / 'existing-runtime.json').read_text())
reader = resources / 'Payload/DamageCollector'
if hashlib.sha256(reader.read_bytes()).hexdigest() != manifest['collectorSHA256']:
    raise SystemExit('The existing collector no longer matches its manifest')
subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(reader)], check=True)
def entitlements(path):
    result = subprocess.run(['/usr/bin/codesign', '-d', '--entitlements', '-', '--xml', str(path)],
                            check=True, capture_output=True)
    return plistlib.loads(result.stdout)
existing_entitlements = entitlements(reader)
if existing_entitlements != {'com.apple.security.cs.debugger': True}:
    raise SystemExit('Unexpected existing reader entitlements; no permission changes were made')
with tempfile.TemporaryDirectory(prefix='adc-metrics-reader-') as temporary:
    temporary = pathlib.Path(temporary)
    compiled = temporary / 'DamageCollector'
    rights = temporary / 'reader.plist'
    rights.write_bytes(plistlib.dumps(existing_entitlements))
    subprocess.run(['/usr/bin/xcrun', 'clang', '-target', 'arm64-apple-macos13', '-O2', '-fobjc-arc', '-framework', 'Foundation',
                    str(source / 'Collector.m'), '-o', str(compiled)], check=True)
    subprocess.run(['/usr/bin/codesign', '--force', '--sign', '-', '--timestamp=none',
                    '--entitlements', str(rights), str(compiled)], check=True)
    subprocess.run(['/usr/bin/codesign', '--verify', '--strict', str(compiled)], check=True)
    if entitlements(compiled) != existing_entitlements:
        raise SystemExit('Reader entitlements changed; refusing to package it')
    shutil.copy2(compiled, output / 'Payload/DamageCollector')
manifest['collectorSHA256'] = hashlib.sha256((output / 'Payload/DamageCollector').read_bytes()).hexdigest()
(output / 'existing-runtime.json').write_text(json.dumps(manifest, indent=2) + '\n')
for name in ['operator-names.json', 'THIRD-PARTY-NOTICES.txt']:
    shutil.copy2(source / name, output / name)
# MAA-compatible fallback for the shared GUI; downloaded tables take priority.
names = json.loads((source / 'operator-names.json').read_text())
(output / 'operators.json').write_text(json.dumps({'chars': {key: {'name': name} for key, name in names.items()}}, ensure_ascii=False))
PY
/usr/bin/xcrun swiftc -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/InstanceLock.swift" "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" \
  "$MACOS_ROOT/bridge/main.swift" -o "$NATIVE_OUT/NativeBridge"
# Sign the new UI bridge independently; the reader was signed above without new entitlements.
/usr/bin/codesign --force --sign - --timestamp=none "$NATIVE_OUT/NativeBridge"
"$NATIVE_OUT/NativeBridge" --resources "$NATIVE_OUT" --check-existing
if [[ "${1:-}" != "--native-only" ]]; then
    cd "$MACOS_ROOT/../gui"
    bun run build
fi
