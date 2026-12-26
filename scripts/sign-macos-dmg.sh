#!/usr/bin/env bash
# Re-signs a verified macOS arm64 DMG with a Developer ID Application certificate, notarizes both
# the .app and the rebuilt .dmg via Apple notarytool (App Store Connect API Key), staples both
# tickets for offline Gatekeeper verification, and runs static-only notarization checks (never
# executing bundled binaries in a credentialed environment; run verify-macos-dmg.sh without
# --static-only in a separate credential-free job).
#
# Usage: scripts/sign-macos-dmg.sh <input-dmg> <output-dmg>
#
# Required environment variables:
#   APPLE_CERTIFICATE_P12_BASE64   Base64-encoded Developer ID Application .p12 certificate
#   APPLE_CERTIFICATE_PASSWORD     Password for the .p12 file
#   APPLE_SIGNING_IDENTITY         Certificate identity, e.g. "Developer ID Application: Name (TEAMID)"
#   APPLE_API_KEY_ID               App Store Connect API Key ID
#   APPLE_API_ISSUER_ID            App Store Connect API Issuer ID (UUID)
#   APPLE_API_KEY_P8_BASE64        Base64-encoded AuthKey_<KEYID>.p8 private key
set -euo pipefail

fail() {
  echo "sign-macos-dmg.sh: $*" >&2
  exit 1
}

if [[ $# -ne 2 ]]; then
  sed -n '2,15s/^# \{0,1\}//p' "$0" >&2
  exit 2
fi

input_dmg="$1"
output_dmg=$(/usr/bin/python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$2")
[[ -f $input_dmg ]] || fail "missing input DMG: $input_dmg"
[[ $(uname -s) == Darwin ]] || fail "must run on macOS"

for var in \
  APPLE_CERTIFICATE_P12_BASE64 \
  APPLE_CERTIFICATE_PASSWORD \
  APPLE_SIGNING_IDENTITY \
  APPLE_API_KEY_ID \
  APPLE_API_ISSUER_ID \
  APPLE_API_KEY_P8_BASE64; do
  [[ -n ${!var:-} ]] || fail "missing required environment variable: $var"
done

root=$(cd "$(dirname "$0")/.." && pwd)
entitlements="$root/macos/entitlements/collector.plist"
[[ -f $entitlements ]] || fail "missing entitlements file: $entitlements"

# Statically verify the input DMG before touching any signing credentials (no bundled binaries executed).
bash "$root/scripts/verify-macos-dmg.sh" --static-only "$input_dmg"

work=$(/usr/bin/mktemp -d "${TMPDIR:-/tmp}/adc-macos-sign.XXXXXX")
mount_dir="$work/mount"
mkdir -p "$mount_dir"
keychain="$work/signing.keychain-db"
keychain_pw=$(/usr/bin/openssl rand -hex 24)
attached=0
keychain_created=0
original_keychains=()

cleanup() {
  if [[ $attached -eq 1 ]]; then
    /usr/bin/hdiutil detach -quiet -force "$mount_dir" >/dev/null 2>&1 || true
  fi
  if [[ ${#original_keychains[@]} -gt 0 ]]; then
    /usr/bin/security list-keychains -d user -s "${original_keychains[@]}" >/dev/null 2>&1 || true
  fi
  if [[ $keychain_created -eq 1 ]]; then
    /usr/bin/security delete-keychain "$keychain" >/dev/null 2>&1 || true
  fi
  /bin/rm -rf "$work"
}
trap cleanup EXIT

# Prepare isolated temporary keychain and App Store Connect API key (tolerates wrapped base64).
p12_file="$work/cert.p12"
api_key_file="$work/AuthKey.p8"
(
  umask 077
  printf '%s' "$APPLE_CERTIFICATE_P12_BASE64" | /usr/bin/tr -d '\r\n[:space:]' | /usr/bin/base64 --decode > "$p12_file"
  printf '%s' "$APPLE_API_KEY_P8_BASE64" | /usr/bin/tr -d '\r\n[:space:]' | /usr/bin/base64 --decode > "$api_key_file"
)

while IFS= read -r kc; do
  kc="${kc#"${kc%%[![:space:]]*}"}"
  kc="${kc%\"}"
  kc="${kc#\"}"
  [[ -n $kc ]] && original_keychains+=("$kc")
done < <(/usr/bin/security list-keychains -d user)

/usr/bin/security create-keychain -p "$keychain_pw" "$keychain"
keychain_created=1
/usr/bin/security set-keychain-settings -lut 21600 "$keychain"
/usr/bin/security unlock-keychain -p "$keychain_pw" "$keychain"
/usr/bin/security import "$p12_file" -P "$APPLE_CERTIFICATE_PASSWORD" -A -t cert -f pkcs12 -k "$keychain"
/usr/bin/security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_pw" "$keychain" >/dev/null
/usr/bin/security list-keychains -d user -s "$keychain" ${original_keychains[@]+"${original_keychains[@]}"}

# Extract verified .app from the input DMG.
/usr/bin/hdiutil attach -nobrowse -readonly -mountpoint "$mount_dir" "$input_dmg" >/dev/null
attached=1
dmg_root="$work/dmg-root"
mkdir -p "$dmg_root"
app="$dmg_root/Arknights Damage Collector.app"
/usr/bin/ditto "$mount_dir/Arknights Damage Collector.app" "$app"
/usr/bin/hdiutil detach -quiet "$mount_dir"
attached=0

resources="$app/Contents/Resources"
runtime="$resources/MacOSRuntime"
/usr/bin/python3 - "$resources/build-info.json" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
info = json.loads(path.read_text(encoding='utf-8'))
info['signMode'] = 'developer-id-notarized'
path.write_text(json.dumps(info, indent=2) + '\n', encoding='utf-8')
path.chmod(0o644)
PY
/usr/bin/xattr -cr "$app"

sign_dev() {
  local target_path="$1"
  shift
  local cmd=(/usr/bin/codesign --force --options runtime --timestamp --keychain "$keychain" --sign "$APPLE_SIGNING_IDENTITY")
  if [[ $# -gt 0 ]]; then
    cmd+=("$@")
  fi
  cmd+=("$target_path")
  "${cmd[@]}"
}

# Inside-out Developer ID + Hardened Runtime signing.
sign_dev "$app/Contents/MacOS/DamageCollector" --entitlements "$entitlements"
collector_sha=$(/usr/bin/shasum -a 256 "$app/Contents/MacOS/DamageCollector" | awk '{print $1}')
/usr/bin/python3 - "$runtime/existing-runtime.json" "$collector_sha" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text(encoding='utf-8'))
manifest['collectorSHA256'] = sys.argv[2]
path.write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
path.chmod(0o644)
PY
sign_dev "$app/Contents/MacOS/NativeBridge"
sign_dev "$app"

submit_notary() {
  local artifact="$1"
  local label="$2"
  local result_json="$work/notary-${label}.json"
  /usr/bin/xcrun notarytool submit "$artifact" \
    --key "$api_key_file" \
    --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER_ID" \
    --wait \
    --output-format json > "$result_json"
  local status submission_id
  status=$(/usr/bin/python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("status", ""))' "$result_json")
  submission_id=$(/usr/bin/python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("id", ""))' "$result_json")
  if [[ $status != "Accepted" ]]; then
    echo "Notarization failed for $label (status=${status:-unknown}, id=${submission_id:-unknown})" >&2
    if [[ -n $submission_id ]]; then
      /usr/bin/xcrun notarytool log "$submission_id" \
        --key "$api_key_file" \
        --key-id "$APPLE_API_KEY_ID" \
        --issuer "$APPLE_API_ISSUER_ID" >&2 || true
    fi
    exit 1
  fi
}

# Notarize and staple the .app first so the dragged app passes offline Gatekeeper checks too.
app_zip="$work/app-notarize.zip"
/usr/bin/ditto -c -k --keepParent "$app" "$app_zip"
submit_notary "$app_zip" app
/usr/bin/xcrun stapler staple "$app"

# Package, sign, notarize, and staple the final DMG.
/bin/ln -s /Applications "$dmg_root/Applications"
staged_dmg="$work/signed.dmg"
/usr/bin/hdiutil create \
  -volname "Arknights Damage Collector" \
  -srcfolder "$dmg_root" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$staged_dmg" >/dev/null
/usr/bin/codesign --force --timestamp \
  --keychain "$keychain" --sign "$APPLE_SIGNING_IDENTITY" "$staged_dmg"
submit_notary "$staged_dmg" dmg
/usr/bin/xcrun stapler staple "$staged_dmg"

# Run static-only notarization verification while signing credentials exist; full runtime
# verification (`NativeBridge --check-package`) runs in a separate credential-free job.
bash "$root/scripts/verify-macos-dmg.sh" --static-only --expect-notarized "$staged_dmg"

mkdir -p "$(dirname "$output_dmg")"
/bin/mv -f "$staged_dmg" "$output_dmg"
echo "Signed and notarized DMG: $output_dmg"
/usr/bin/shasum -a 256 "$output_dmg"
