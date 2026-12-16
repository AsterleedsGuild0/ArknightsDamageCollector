#!/bin/bash
set -euo pipefail
PROJECT_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if ! command -v cargo >/dev/null 2>&1 && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
    export PATH="$HOME/.bun/bin:$PATH"
fi
for tool in cargo bun; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Missing build tool: $tool. See macos/README.md." >&2
        exit 1
    fi
done
if [[ "$(uname -m)" != "arm64" || "$(uname -s)" != "Darwin" ]]; then
    echo "The macOS build requires an Apple Silicon Mac." >&2
    exit 1
fi
/usr/bin/xcrun --find swiftc >/dev/null
cd "$PROJECT_ROOT"
bun gui/scripts/check-bun.js
cargo_output=$(cargo metadata --format-version 1 --no-deps --locked |
    bun -e 'import { resolve } from "node:path"; console.log(resolve((await Bun.stdin.json()).target_directory))')
# Tauri runs Cargo from gui/src-tauri. Keep a relative target directory rooted here.
export CARGO_TARGET_DIR="$cargo_output"
cd gui
unset TAURI_CONFIG
CHECK_CACHE=node_modules/.cache/adc-macos
TIMEFORMAT='[package] Dependencies and check cache preparation: %3R s'
time {
    bun install --frozen-lockfile
    /usr/bin/python3 -B "$PROJECT_ROOT/macos/frontend_cache.py" "$CHECK_CACHE" "$(bun --version)"
}
TIMEFORMAT='[package] Frontend typecheck: %3R s'
time bun run typecheck --incremental --tsBuildInfoFile "$CHECK_CACHE/vue.tsbuildinfo"
TIMEFORMAT='[package] Frontend lint: %3R s'
time bun run lint --cache --cache-strategy content --cache-location "$CHECK_CACHE/eslint"
# Tauri runs the production preparation hook before Cargo. Cargo reports its own elapsed time.
TIMEFORMAT='[package] Tauri build (includes preparation and Cargo): %3R s'
time bun --bun run tauri build --ci --no-bundle --no-sign -- --locked
TIMEFORMAT='[package] Tauri app bundle: %3R s'
time bun --bun run tauri bundle --ci --bundles app --no-sign
APP="$cargo_output/release/bundle/macos/Arknights Damage Collector.app"
# Place Mach-O helper executables in Contents/MacOS (Apple bundle layout); Contents/Resources holds only static data.
/bin/cp -p "$PROJECT_ROOT/macos/build/tauri/MacOS/NativeBridge" "$APP/Contents/MacOS/NativeBridge"
/bin/cp -p "$PROJECT_ROOT/macos/build/tauri/MacOS/DamageCollector" "$APP/Contents/MacOS/DamageCollector"
/bin/rm -rf "$APP/Contents/Resources/MacOSRuntime/Payload" \
  "$APP/Contents/Resources/MacOSRuntime/NativeBridge" \
  "$APP/Contents/Resources/MacOSRuntime/DamageCollector"
/bin/chmod 0755 "$APP/Contents/MacOS/NativeBridge" "$APP/Contents/MacOS/DamageCollector"
/usr/bin/xattr -cr "$APP"
# Sign the outer GUI bundle last; do not use --deep or re-sign nested helpers.
TIMEFORMAT='[package] App signing: %3R s'
time /usr/bin/codesign --force --sign - --timestamp=none "$APP"
TIMEFORMAT='[package] Strict app signature verification: %3R s'
time /usr/bin/codesign --verify --strict "$APP"
RUNTIME="$APP/Contents/Resources/MacOSRuntime"
TIMEFORMAT='[package] Bundled runtime verification: %3R s'
time {
    /usr/bin/codesign --verify --strict "$APP/Contents/MacOS/DamageCollector"
    /usr/bin/codesign --verify --strict "$APP/Contents/MacOS/NativeBridge"
    "$APP/Contents/MacOS/NativeBridge" --resources "$RUNTIME" --collector "$APP/Contents/MacOS/DamageCollector" --check-package
    if [[ -n "${DPS_EXISTING_RESOURCES:-}" || "${ADC_CHECK_EXISTING:-0}" == "1" ]]; then
        "$APP/Contents/MacOS/NativeBridge" --resources "$RUNTIME" --collector "$APP/Contents/MacOS/DamageCollector" --check-existing
    fi
}
echo "Built: $APP"
