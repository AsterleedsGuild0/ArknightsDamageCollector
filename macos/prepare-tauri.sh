#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")" && pwd)"
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
    export PATH="$HOME/.bun/bin:$PATH"
fi
# Cargo watches MacOSRuntime recursively, including directory mtimes.
# Keep Mach-O executables out of MacOSRuntime (bundled into Contents/Resources) so
# Contents/Resources holds only non-executable static files and Contents/MacOS holds
# helpers bundled automatically via tauri.macos.conf.json externalBin.
TARGET_TRIPLE="aarch64-apple-darwin"
BUILD="$MACOS_ROOT/build/tauri"
mkdir -p "$BUILD"
STAGING="$(/usr/bin/mktemp -d "$BUILD/.runtime.XXXXXX")"
cleanup() {
    # Retain staging whenever publication did not finish cleanly (commit or full rollback),
    # or if any backup exists while its target tree is missing.
    if [[ -e "$STAGING/.publish-incomplete" ||
          (-d "$STAGING/previous" && ! -e "$BUILD/MacOSRuntime") ||
          (-d "$STAGING/previous-MacOS" && ! -e "$BUILD/MacOS") ]]; then
        echo "Previous runtime backup retained at $STAGING" >&2
    else
        /bin/rm -rf "$STAGING"
    fi
}
trap cleanup EXIT
NATIVE_OUT="$STAGING/MacOSRuntime"
BIN_OUT="$STAGING/MacOS"
mkdir -p "$NATIVE_OUT" "$BIN_OUT"
bun "$MACOS_ROOT/overlay-defaults.ts" > "$NATIVE_OUT/overlay-defaults.json"
/bin/chmod 0644 "$NATIVE_OUT/overlay-defaults.json"
COLLECTOR_SIDE="$BIN_OUT/DamageCollector-$TARGET_TRIPLE"
BRIDGE_SIDE="$BIN_OUT/NativeBridge-$TARGET_TRIPLE"
TIMEFORMAT='[package] Reader checks, build, signing and resources: %3R s'
time /usr/bin/python3 -B "$MACOS_ROOT/package-runtime.py" "$MACOS_ROOT" "$NATIVE_OUT" --collector-out "$COLLECTOR_SIDE"
/bin/cp -p "$COLLECTOR_SIDE" "$BIN_OUT/DamageCollector"
TIMEFORMAT='[package] Swift bridge (includes cache lookup and signing): %3R s'
time /usr/bin/python3 -B "$MACOS_ROOT/build_bridge.py" "$BRIDGE_SIDE" \
  -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/InstanceLock.swift" "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayPlacement.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" \
  "$MACOS_ROOT/bridge/main.swift"
/bin/cp -p "$BRIDGE_SIDE" "$BIN_OUT/NativeBridge"
TIMEFORMAT='[package] Prepared runtime verification: %3R s'
time {
    /usr/bin/codesign --verify --strict "$COLLECTOR_SIDE"
    /usr/bin/codesign --verify --strict "$BRIDGE_SIDE"
    "$BRIDGE_SIDE" --resources "$NATIVE_OUT" --collector "$COLLECTOR_SIDE" --check-package
    if [[ -n "${DPS_EXISTING_RESOURCES:-}" || "${ADC_CHECK_EXISTING:-0}" == "1" ]]; then
        "$BRIDGE_SIDE" --resources "$NATIVE_OUT" --collector "$COLLECTOR_SIDE" --check-existing
    fi
}
/usr/bin/python3 -B "$MACOS_ROOT/publish_runtime.py" "$STAGING" MacOSRuntime MacOS
if [[ -f "$STAGING/bridge.sha256" ]]; then
    /bin/mv -f "$STAGING/bridge.sha256" "$BUILD/bridge.sha256"
fi
if [[ "${1:-}" != "--native-only" ]]; then
    cd "$MACOS_ROOT/../gui"
    TIMEFORMAT='[package] Frontend build: %3R s'
    time bun run build
fi
