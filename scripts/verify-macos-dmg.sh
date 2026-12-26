#!/usr/bin/env bash
# Mounts a packaged macOS arm64 DMG read-only and verifies bundle layout, Mach-O architecture,
# least-privilege entitlements, file permissions, licenses, operator table, and package runtime.
#
# Usage: scripts/verify-macos-dmg.sh [--static-only] [--expect-notarized] <path-to-dmg>
set -euo pipefail

fail() {
  echo "verify-macos-dmg.sh: $*" >&2
  exit 1
}

static_only=0
expect_notarized=0
dmg=""
while [[ $# -gt 0 ]]; do
  case "$1" in
  --static-only)
    static_only=1
    shift
    ;;
  --expect-notarized)
    expect_notarized=1
    shift
    ;;
  -h | --help)
    sed -n '2,6s/^# \{0,1\}//p' "$0"
    exit 0
    ;;
  -*)
    fail "unknown option: $1"
    ;;
  *)
    [[ -z $dmg ]] || fail "unexpected extra argument: $1"
    dmg="$1"
    shift
    ;;
  esac
done

[[ -n $dmg && -f $dmg ]] || fail "missing DMG: ${dmg:-<none>}"
[[ $(uname -s) == Darwin ]] || fail "must run on macOS"

mount_dir=$(/usr/bin/mktemp -d "${TMPDIR:-/tmp}/adc-dmg-verify.XXXXXX")
attached=0
cleanup() {
  if [[ $attached -eq 1 ]]; then
    /usr/bin/hdiutil detach -quiet -force "$mount_dir" >/dev/null 2>&1 || true
  fi
  /bin/rm -rf "$mount_dir"
}
trap cleanup EXIT

/usr/bin/hdiutil attach -nobrowse -readonly -mountpoint "$mount_dir" "$dmg" >/dev/null
attached=1

app="$mount_dir/Arknights Damage Collector.app"
[[ -d $app ]] || fail "DMG is missing Arknights Damage Collector.app"
[[ -L "$mount_dir/Applications" ]] || fail "DMG is missing /Applications symlink"
[[ $(/usr/bin/readlink "$mount_dir/Applications") == "/Applications" ]] ||
  fail "Applications symlink does not point to /Applications"

# Check top-level DMG cleanliness (ignore macOS hidden filesystem entries like .Trashes/.fseventsd).
unexpected_top=$(/usr/bin/python3 - "$mount_dir" <<'PY'
import os, sys
allowed = {'Arknights Damage Collector.app', 'Applications'}
bad = [name for name in os.listdir(sys.argv[1]) if not name.startswith('.') and name not in allowed]
print('\n'.join(sorted(bad)))
PY
)
[[ -z $unexpected_top ]] || fail "unexpected top-level DMG entries: $unexpected_top"

plist="$app/Contents/Info.plist"
[[ -f $plist ]] || fail "missing Info.plist"
/usr/bin/plutil -lint "$plist" >/dev/null || fail "invalid Info.plist"
bundle_id=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$plist")
[[ $bundle_id == "io.github.asterleedsguild0.arknights-damage-collector" ]] ||
  fail "unexpected CFBundleIdentifier: $bundle_id"
min_macos=$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$plist")
[[ $min_macos == "13.0" ]] || fail "unexpected LSMinimumSystemVersion: $min_macos"

gui_bin="$app/Contents/MacOS/arknights-damage-gui"
bridge_bin="$app/Contents/MacOS/NativeBridge"
collector_bin="$app/Contents/MacOS/DamageCollector"
resources="$app/Contents/Resources"
runtime="$resources/MacOSRuntime"

for bin in "$gui_bin" "$bridge_bin" "$collector_bin"; do
  [[ -f $bin && ! -L $bin && -x $bin ]] || fail "missing executable: $bin"
  mode=$(/usr/bin/stat -f '%Lp' "$bin")
  [[ $mode == "755" ]] || fail "expected mode 755 on $bin, got $mode"
  bin_kind=$(/usr/bin/file -b "$bin")
  grep -Eq '^Mach-O 64-bit executable arm64$' <<< "$bin_kind" ||
    fail "expected arm64 Mach-O executable for $bin: $bin_kind"
  /usr/bin/codesign --verify --strict --verbose=2 "$bin" 2>/dev/null ||
    fail "strict codesign verification failed for $bin"
done

# Ensure Contents/MacOS holds only the three expected Mach-O executables (no data files).
unexpected_macos=$(/usr/bin/python3 - "$app/Contents/MacOS" <<'PY'
import os, sys
allowed = {'arknights-damage-gui', 'NativeBridge', 'DamageCollector'}
bad = [name for name in os.listdir(sys.argv[1]) if name not in allowed]
print('\n'.join(sorted(bad)))
PY
)
[[ -z $unexpected_macos ]] || fail "unexpected files in Contents/MacOS: $unexpected_macos"

# Ensure Contents/Resources contains zero Mach-O binaries (Apple bundle layout compliance).
macho_in_resources=$(/usr/bin/python3 - "$resources" <<'PY'
import os, sys
root = sys.argv[1]
magics = {
    b'\xcf\xfa\xed\xfe', b'\xfe\xed\xfa\xcf',
    b'\xce\xfa\xed\xfe', b'\xfe\xed\xfa\xce',
    b'\xca\xfe\xba\xbe', b'\xbe\xba\xfe\xca',
    b'\xca\xfe\xba\xbf', b'\xbf\xba\xfe\xca',
}
bad = []
for dirpath, _, filenames in os.walk(root):
    for name in filenames:
        path = os.path.join(dirpath, name)
        with open(path, 'rb') as f:
            head = f.read(4)
        if head in magics:
            bad.append(os.path.relpath(path, root))
print('\n'.join(sorted(bad)))
PY
)
[[ -z $macho_in_resources ]] || fail "Mach-O binary found under Contents/Resources: $macho_in_resources"

# Verify least-privilege entitlements on every binary and the outer app.
/usr/bin/python3 - "$app" "$gui_bin" "$bridge_bin" "$collector_bin" <<'PY'
import plistlib, subprocess, sys

app, gui_bin, bridge_bin, collector_bin = sys.argv[1:5]

def read_entitlements(path: str) -> dict:
    proc = subprocess.run(
        ['/usr/bin/codesign', '-d', '--entitlements', '-', '--xml', path],
        check=True,
        capture_output=True,
    )
    if not proc.stdout.strip():
        return {}
    return plistlib.loads(proc.stdout)

collector_ent = read_entitlements(collector_bin)
if collector_ent != {'com.apple.security.cs.debugger': True}:
    raise SystemExit(f'DamageCollector entitlements mismatch: {collector_ent!r}')

for label, path in [('app', app), ('arknights-damage-gui', gui_bin), ('NativeBridge', bridge_bin)]:
    ent = read_entitlements(path)
    if ent:
        raise SystemExit(f'{label} must not carry entitlements, found: {ent!r}')
PY

/usr/bin/codesign --verify --strict --verbose=2 "$app" 2>/dev/null ||
  fail "strict codesign verification failed for app bundle"
/usr/bin/codesign --verify --deep --strict "$app" 2>/dev/null ||
  fail "deep strict codesign verification failed for app bundle"

# Verify required static resources, world-readable 0644 permissions, licenses, and operators.json.
required_files=(
  "$resources/LICENSE"
  "$resources/THIRD-PARTY-NOTICES.txt"
  "$resources/THIRD-PARTY-LICENSES.txt"
  "$resources/MAA-OPERATORS-LICENSE.txt"
  "$resources/build-info.json"
  "$runtime/overlay-defaults.json"
  "$runtime/existing-runtime.json"
  "$runtime/operators.json"
  "$runtime/operator-names.json"
)
for file in "${required_files[@]}"; do
  [[ -f $file && ! -L $file && -s $file ]] || fail "missing or empty resource: $file"
  mode=$(/usr/bin/stat -f '%Lp' "$file")
  [[ $mode == "644" ]] || fail "expected mode 644 on $file, got $mode"
done

grep -q 'GNU AFFERO GENERAL PUBLIC LICENSE' "$resources/MAA-OPERATORS-LICENSE.txt" ||
  fail "MAA-OPERATORS-LICENSE.txt does not contain AGPL text"

/usr/bin/python3 - "$runtime/operators.json" <<'PY'
import json, os, sys
path = sys.argv[1]
if os.path.getsize(path) > 8 * 1024 * 1024:
    raise SystemExit('operators.json exceeds 8 MiB')
data = json.loads(open(path, encoding='utf-8').read())
chars = data.get('chars')
if not isinstance(chars, dict):
    raise SystemExit('operators.json missing chars object')
named = [
    k for k, v in chars.items()
    if k.startswith('char_') and isinstance(v, dict)
    and isinstance(v.get('name'), str) and v['name'] and len(v['name']) <= 64
]
if not named:
    raise SystemExit('operators.json names no operator')
print(f'Verified operators.json: {len(named)} operators')
PY

# Static verification of existing-runtime.json, collector SHA-256, and overlay-defaults.json
# without executing any bundled binary.
/usr/bin/python3 - "$runtime/existing-runtime.json" "$collector_bin" "$runtime/overlay-defaults.json" <<'PY'
import hashlib, json, pathlib, sys

manifest_path, collector_path, defaults_path = map(pathlib.Path, sys.argv[1:4])
manifest = json.loads(manifest_path.read_text(encoding='utf-8'))
if manifest.get('clientIdentifier') != 'local.arknights.damageprobe.catalyst.20261207':
    raise SystemExit(f"unexpected clientIdentifier: {manifest.get('clientIdentifier')!r}")
if manifest.get('clientVersion') != '2.8.01':
    raise SystemExit(f"unexpected clientVersion: {manifest.get('clientVersion')!r}")
metadata = manifest.get('metadataSHA256')
if metadata and metadata != 'bb5be8ee6fe7ad3621b17cc5ef990da3c3551c13e7a83af2af6c5125c1dea486':
    raise SystemExit(f'unexpected metadataSHA256: {metadata!r}')
actual_collector = hashlib.sha256(collector_path.read_bytes()).hexdigest()
if manifest.get('collectorSHA256') != actual_collector:
    raise SystemExit('existing-runtime.json collectorSHA256 does not match DamageCollector')
defaults = json.loads(defaults_path.read_text(encoding='utf-8'))
if not isinstance(defaults, dict) or not isinstance(defaults.get('defaults'), dict) or not isinstance(defaults.get('ranges'), dict):
    raise SystemExit('overlay-defaults.json missing defaults/ranges objects')
PY

if [[ $expect_notarized -eq 1 ]]; then
  for target in "$collector_bin" "$bridge_bin" "$gui_bin" "$app"; do
    sig_info=$(/usr/bin/codesign -dvv "$target" 2>&1)
    grep -q 'Authority=Developer ID Application:' <<< "$sig_info" ||
      fail "missing Developer ID Application signature on $target"
    grep -Eq 'flags=.*runtime' <<< "$sig_info" ||
      fail "missing Hardened Runtime flag on $target"
    grep -Eq '^Timestamp=' <<< "$sig_info" ||
      fail "missing secure timestamp on $target"
  done
  dmg_sig_info=$(/usr/bin/codesign -dvv "$dmg" 2>&1)
  grep -q 'Authority=Developer ID Application:' <<< "$dmg_sig_info" ||
    fail "missing Developer ID Application signature on DMG"
  grep -Eq '^Timestamp=' <<< "$dmg_sig_info" ||
    fail "missing secure timestamp on DMG"
  /usr/bin/xcrun stapler validate "$app" >/dev/null || fail "stapler validate failed for app"
  /usr/bin/xcrun stapler validate "$dmg" >/dev/null || fail "stapler validate failed for DMG"
  /usr/sbin/spctl --assess --type execute -vv "$app" >/dev/null 2>&1 ||
    fail "spctl execute assessment failed for app"
  /usr/sbin/spctl --assess --type open --context context:primary-signature -vv "$dmg" >/dev/null 2>&1 ||
    fail "spctl open assessment failed for DMG"
  echo "Verified Developer ID signature, Hardened Runtime, timestamps, stapled tickets, and Gatekeeper assessment."
fi

# Execute bundled NativeBridge --check-package only after all static/notarization checks pass,
# and never in --static-only (credentialed) mode.
if [[ $static_only -eq 0 ]]; then
  "$bridge_bin" --resources "$runtime" --collector "$collector_bin" --check-package
fi

echo "Verified macOS DMG: $dmg"
