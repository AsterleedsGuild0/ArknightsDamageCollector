#!/usr/bin/env bash
# Builds and verifies the macOS Apple Silicon (arm64) DMG purely from source:
# the Tauri GUI, Swift NativeBridge, Objective-C DamageCollector (with minimal
# com.apple.security.cs.debugger entitlement), fresh MAA operators.json + AGPL license,
# GPLv3 LICENSE, merged THIRD-PARTY-NOTICES.txt, and generated THIRD-PARTY-LICENSES.txt.
#
# Usage: scripts/dist-macos.sh [output-dir] [--app-version X.Y.Z] [--operators-dir DIR]
#
# By default signs ad-hoc (no Apple Developer credentials required). If ADC_CODESIGN_IDENTITY
# is set, signs inside-out with Hardened Runtime and timestamps (for notarization use
# scripts/sign-macos-dmg.sh in a protected release environment).
set -euo pipefail

usage() { sed -n '2,11s/^# \{0,1\}//p' "$0"; }
fail() {
  echo "dist-macos.sh: $*" >&2
  exit 1
}

out_arg=""
app_version=""
operators_dir=""
while [[ $# -gt 0 ]]; do
  case "$1" in
  -h | --help)
    usage
    exit 0
    ;;
  --output-dir)
    [[ $# -ge 2 ]] || fail "--output-dir requires an argument"
    out_arg="$2"
    shift 2
    ;;
  --app-version)
    [[ $# -ge 2 ]] || fail "--app-version requires an argument"
    app_version="$2"
    shift 2
    ;;
  --operators-dir)
    [[ $# -ge 2 ]] || fail "--operators-dir requires an argument"
    operators_dir="$2"
    shift 2
    ;;
  -*)
    fail "unknown option: $1"
    ;;
  *)
    [[ -z $out_arg ]] || fail "unexpected extra argument: $1"
    out_arg="$1"
    shift
    ;;
  esac
done

[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || fail "builds on macOS arm64 (Apple Silicon) only"

normalized_app_version=""
if [[ -n $app_version ]]; then
  if [[ ! $app_version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    fail "--app-version must be X.Y.Z numeric (got: $app_version)"
  fi
fi

if ! command -v cargo >/dev/null 2>&1 && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
  export PATH="$HOME/.bun/bin:$PATH"
fi

for tool in cargo rustc bun curl git xcrun codesign hdiutil shasum file python3 plutil; do
  command -v "$tool" >/dev/null 2>&1 || fail "missing $tool"
done
/usr/bin/xcrun --find clang >/dev/null
/usr/bin/xcrun --find swiftc >/dev/null

root=$(cd "$(dirname "$0")/.." && pwd)
out_dir=$(/usr/bin/python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "${out_arg:-$root/dist}")
if [[ -n $operators_dir ]]; then
  operators_dir=$(/usr/bin/python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$operators_dir")
fi
target="aarch64-apple-darwin"
maa_sources=(
  https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main
  https://cdn.jsdelivr.net/gh/MaaAssistantArknights/MaaResource@main
)
maa() {
  local source
  for source in "${maa_sources[@]}"; do
    curl -fsSL --retry 2 --max-time 120 -o "$2" "$source/$1" && return
    rm -f "$2"
  done
  fail "cannot download $1 from MaaResource"
}

cd "$root"
bun "$root/gui/scripts/check-bun.js"

commit=$(git rev-parse HEAD)
dirty=false
label="${commit:0:12}"
if [[ -n $(git status --porcelain) ]]; then
  dirty=true
  label="${label}-dirty"
fi
archive_name="ArknightsDamageCollector-${label}-macos-arm64"

mkdir -p "$out_dir"
stage=$(/usr/bin/mktemp -d "$out_dir/.dist-macos.XXXXXX")
trap '/bin/rm -rf "$stage"' EXIT

# Download (or copy local) MAA operators.json and AGPL license and validate before building.
operators_file="$stage/operators.json"
maa_license_file="$stage/MAA-OPERATORS-LICENSE.txt"
operator_source="${maa_sources[0]}/resource/battle_data.json"
operator_mode="download"
if [[ -n $operators_dir ]]; then
  operator_mode="local"
  [[ -f "$operators_dir/operators.json" ]] || fail "missing $operators_dir/operators.json"
  [[ -f "$operators_dir/MAA-OPERATORS-LICENSE.txt" ]] || fail "missing $operators_dir/MAA-OPERATORS-LICENSE.txt"
  cp "$operators_dir/operators.json" "$operators_file"
  cp "$operators_dir/MAA-OPERATORS-LICENSE.txt" "$maa_license_file"
else
  echo "Downloading operators.json and MAA license"
  maa resource/battle_data.json "$operators_file"
  maa LICENSE "$maa_license_file"
fi

grep -q 'GNU AFFERO GENERAL PUBLIC LICENSE' "$maa_license_file" ||
  fail "the MAA license download is not the AGPL text"
# shellcheck disable=SC2016 # JavaScript, not shell, expands the template literal.
bun -e '
  const file = Bun.file(Bun.argv.at(-1));
  if (file.size > 8 * 1024 * 1024) throw new Error("operators.json is larger than 8 MiB");
  const data = JSON.parse(await file.text());
  const named = Object.entries(data.chars ?? {}).filter(
    ([key, entry]) =>
      key.startsWith("char_") &&
      typeof entry?.name === "string" &&
      entry.name !== "" &&
      [...entry.name].length <= 64,
  );
  if (named.length === 0) throw new Error("operators.json names no operator");
  console.log(`operators.json: ${named.length} operators`);
' "$operators_file"

cargo_output=$(cargo metadata --format-version 1 --no-deps --locked |
  bun -e 'import { resolve } from "node:path"; console.log(resolve((await Bun.stdin.json()).target_directory))')
export CARGO_TARGET_DIR="$cargo_output"
export ADC_OPERATORS_FILE="$operators_file"

if command -v rustup >/dev/null 2>&1; then
  grep -qx "$target" < <(rustup target list --installed) || rustup target add "$target"
fi

config_args=()
if [[ -n $app_version ]]; then
  normalized_app_version=$(/usr/bin/python3 -B "$root/macos/app_version.py" "$app_version")
  if [[ -n $normalized_app_version ]]; then
    version_cfg="$stage/tauri-version.json"
    printf '{"version":"%s"}\n' "$normalized_app_version" > "$version_cfg"
    config_args=(--config "$version_cfg")
  else
    echo "dist-macos.sh: warning: version '$app_version' exceeds SemVer u64 range; keeping default tauri.conf.json version" >&2
  fi
fi

echo "Building macOS GUI and native runtime from source"
(
  cd "$root/gui"
  unset TAURI_CONFIG
  bun install --frozen-lockfile
  bun --bun run tauri build --ci --no-bundle --no-sign --target "$target" ${config_args[@]+"${config_args[@]}"} -- --locked
  bun --bun run tauri bundle --ci --bundles app --no-sign --target "$target" ${config_args[@]+"${config_args[@]}"}
)

# Verify compiler evidence of embedded frontend assets (parity with dist-windows.ps1).
depfile="$cargo_output/$target/release/arknights-damage-gui.d"
[[ -f $depfile ]] || fail "missing rustc depfile: $depfile"
for ext in html js css; do
  grep -Eq "/tauri-codegen-assets/[a-f0-9]+\.${ext}([[:space:]]|$)" "$depfile" ||
    fail "release GUI is missing compiler evidence of embedded .$ext assets"
done
grep -Fq '/dist/index.html' "$depfile" || fail "release GUI did not include dist/index.html"
[[ $(git rev-parse HEAD) == "$commit" ]] || fail "HEAD changed during the build"

built_app="$cargo_output/$target/release/bundle/macos/Arknights Damage Collector.app"
[[ -d $built_app ]] || fail "expected Tauri app bundle at $built_app"

dmg_root="$stage/dmg-root"
mkdir -p "$dmg_root"
app="$dmg_root/Arknights Damage Collector.app"
/usr/bin/ditto "$built_app" "$app"

# Verify Tauri externalBin bundled both Mach-O helpers into Contents/MacOS and remove any stale files in Resources.
[[ -f "$app/Contents/MacOS/NativeBridge" ]] || fail "missing bundled Contents/MacOS/NativeBridge"
[[ -f "$app/Contents/MacOS/DamageCollector" ]] || fail "missing bundled Contents/MacOS/DamageCollector"
/bin/rm -rf "$app/Contents/Resources/MacOSRuntime/Payload" \
  "$app/Contents/Resources/MacOSRuntime/NativeBridge" \
  "$app/Contents/Resources/MacOSRuntime/DamageCollector"

resources="$app/Contents/Resources"
runtime="$resources/MacOSRuntime"
mkdir -p "$runtime"

# Copy GPLv3 LICENSE, MAA AGPL license, merged third-party notices, and generated crate/npm licenses.
/bin/cp "$root/LICENSE" "$resources/LICENSE"
/bin/cp "$maa_license_file" "$resources/MAA-OPERATORS-LICENSE.txt"
/bin/cp "$operators_file" "$runtime/operators.json"
{
  cat "$root/THIRD-PARTY-NOTICES.txt"
  printf '\n'
  cat "$root/macos/THIRD-PARTY-NOTICES.txt"
} > "$resources/THIRD-PARTY-NOTICES.txt"
/bin/rm -f "$runtime/THIRD-PARTY-NOTICES.txt"

echo "Generating THIRD-PARTY-LICENSES.txt for $target"
bun "$root/scripts/third-party-licenses.js" "$resources/THIRD-PARTY-LICENSES.txt" \
  "$target=arknights-damage-gui"

resolved_version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")
sign_mode="ad-hoc"
if [[ -n ${ADC_CODESIGN_IDENTITY:-} ]]; then
  sign_mode="developer-id"
fi
/usr/bin/python3 - "$resources/build-info.json" "$commit" "$dirty" "$target" "$resolved_version" "$sign_mode" "$operator_source" "$operator_mode" <<'PY'
import json, sys
out, commit, dirty, target, version, sign_mode, op_source, op_mode = sys.argv[1:9]
data = {
    'commit': commit,
    'dirty': dirty == 'true',
    'target': target,
    'appVersion': version,
    'signMode': sign_mode,
    'operatorSource': op_source,
    'operatorNamesMode': op_mode,
}
with open(out, 'w', encoding='utf-8') as f:
    json.dump(data, f, indent=2)
    f.write('\n')
PY

# Normalize permissions before signing so installed apps are readable by every local account.
/usr/bin/find "$app" -type d -exec /bin/chmod 0755 {} +
/usr/bin/find "$resources" -type f -exec /bin/chmod 0644 {} +
/bin/chmod 0644 "$app/Contents/Info.plist"
/bin/chmod 0755 \
  "$app/Contents/MacOS/arknights-damage-gui" \
  "$app/Contents/MacOS/NativeBridge" \
  "$app/Contents/MacOS/DamageCollector"
/usr/bin/xattr -cr "$app"

sign_target() {
  local target_path="$1"
  shift
  local cmd=(/usr/bin/codesign --force)
  if [[ $# -gt 0 ]]; then
    cmd+=("$@")
  fi
  if [[ -n ${ADC_CODESIGN_IDENTITY:-} ]]; then
    cmd+=(--options runtime --timestamp --sign "$ADC_CODESIGN_IDENTITY")
    if [[ -n ${ADC_CODESIGN_KEYCHAIN:-} ]]; then
      cmd+=(--keychain "$ADC_CODESIGN_KEYCHAIN")
    fi
  else
    cmd+=(--sign - --timestamp=none)
  fi
  cmd+=("$target_path")
  "${cmd[@]}"
}

# Inside-out least-privilege signing:
# 1. Sign DamageCollector with com.apple.security.cs.debugger only.
# 2. Record its final signed SHA-256 in existing-runtime.json.
# 3. Sign NativeBridge with no entitlements.
# 4. Sign the outer .app last (no --deep, no entitlements), sealing existing-runtime.json.
sign_target "$app/Contents/MacOS/DamageCollector" --entitlements "$root/macos/entitlements/collector.plist"
collector_sha=$(/usr/bin/shasum -a 256 "$app/Contents/MacOS/DamageCollector" | awk '{print $1}')
/usr/bin/python3 - "$runtime/existing-runtime.json" "$collector_sha" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text(encoding='utf-8'))
manifest['collectorSHA256'] = sys.argv[2]
path.write_text(json.dumps(manifest, indent=2) + '\n', encoding='utf-8')
path.chmod(0o644)
PY
sign_target "$app/Contents/MacOS/NativeBridge"
sign_target "$app"

# Package deterministic read-only UDZO DMG with /Applications drag-and-drop link.
/bin/ln -s /Applications "$dmg_root/Applications"
staged_dmg="$stage/${archive_name}.dmg"
/usr/bin/hdiutil create \
  -volname "Arknights Damage Collector" \
  -srcfolder "$dmg_root" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$staged_dmg" >/dev/null

if [[ -n ${ADC_CODESIGN_IDENTITY:-} ]]; then
  dmg_cmd=(/usr/bin/codesign --force --timestamp --sign "$ADC_CODESIGN_IDENTITY")
  if [[ -n ${ADC_CODESIGN_KEYCHAIN:-} ]]; then
    dmg_cmd+=(--keychain "$ADC_CODESIGN_KEYCHAIN")
  fi
  dmg_cmd+=("$staged_dmg")
  "${dmg_cmd[@]}"
fi

bash "$root/scripts/verify-macos-dmg.sh" "$staged_dmg"

final_dmg="$out_dir/${archive_name}.dmg"
/bin/mv -f "$staged_dmg" "$final_dmg"
dmg_sha=$(/usr/bin/shasum -a 256 "$final_dmg" | awk '{print $1}')
echo "Package: $final_dmg"
echo "SHA-256: $dmg_sha"
