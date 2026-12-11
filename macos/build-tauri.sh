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
    echo "The existing macOS runtime requires an Apple Silicon Mac." >&2
    exit 1
fi
/usr/bin/xcrun --find swiftc >/dev/null
cd "$PROJECT_ROOT"
cargo_output=$(cargo metadata --format-version 1 --no-deps --locked |
    bun -e 'console.log((await Bun.stdin.json()).target_directory)')
cd gui
unset TAURI_CONFIG
# The upstream lockfile is retained. Use a Bun release that supports its format (1.4+).
bun install --frozen-lockfile
bun run typecheck
bun run lint
bun --bun run tauri build --ci --bundles app -- --locked
# Sign the new GUI bundle only; do not use --deep or re-sign the nested reader.
APP="$cargo_output/release/bundle/macos/Arknights Damage Collector.app"
/usr/bin/codesign --force --sign - --timestamp=none "$APP"
/usr/bin/codesign --verify --strict "$APP"
# Check the final package, including the collector fingerprint, after bundling.
RUNTIME="$APP/Contents/Resources/MacOSRuntime"
"$RUNTIME/NativeBridge" --resources "$RUNTIME" --check-existing
echo "Built: $APP"
