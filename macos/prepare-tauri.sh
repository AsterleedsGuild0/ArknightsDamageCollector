#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")" && pwd)"
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
    export PATH="$HOME/.bun/bin:$PATH"
fi
# Cargo watches MacOSRuntime recursively, including directory mtimes.
# Keep Mach-O executables out of MacOSRuntime (bundled into Contents/Resources) so
# Contents/Resources holds only non-executable static files and Contents/MacOS holds helpers.
BUILD="$MACOS_ROOT/build/tauri"
mkdir -p "$BUILD"
STAGING="$(/usr/bin/mktemp -d "$BUILD/.runtime.XXXXXX")"
cleanup() {
    # Keep the last verified tree recoverable even if publication was interrupted.
    if [[ -d "$STAGING/previous" && ! -e "$BUILD/MacOSRuntime" ]]; then
        echo "Previous runtime retained at $STAGING/previous" >&2
    elif [[ -d "$STAGING/previous-MacOS" && ! -e "$BUILD/MacOS" ]]; then
        echo "Previous executables retained at $STAGING/previous-MacOS" >&2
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
TIMEFORMAT='[package] Reader checks, build, signing and resources: %3R s'
time /usr/bin/python3 -B "$MACOS_ROOT/package-runtime.py" "$MACOS_ROOT" "$NATIVE_OUT" --collector-out "$BIN_OUT/DamageCollector"
TIMEFORMAT='[package] Swift bridge (includes cache lookup and signing): %3R s'
time /usr/bin/python3 -B "$MACOS_ROOT/build_bridge.py" "$BIN_OUT/NativeBridge" \
  -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/InstanceLock.swift" "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayPlacement.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" \
  "$MACOS_ROOT/bridge/main.swift"
TIMEFORMAT='[package] Prepared runtime verification: %3R s'
time {
    /usr/bin/codesign --verify --strict "$BIN_OUT/DamageCollector"
    /usr/bin/codesign --verify --strict "$BIN_OUT/NativeBridge"
    "$BIN_OUT/NativeBridge" --resources "$NATIVE_OUT" --collector "$BIN_OUT/DamageCollector" --check-package
    if [[ -n "${DPS_EXISTING_RESOURCES:-}" || "${ADC_CHECK_EXISTING:-0}" == "1" ]]; then
        "$BIN_OUT/NativeBridge" --resources "$NATIVE_OUT" --collector "$BIN_OUT/DamageCollector" --check-existing
    fi
}
/usr/bin/python3 -B "$MACOS_ROOT/publish_runtime.py" "$STAGING" MacOSRuntime
/usr/bin/python3 -B "$MACOS_ROOT/publish_runtime.py" "$STAGING" MacOS
if [[ -f "$STAGING/bridge.sha256" ]]; then
    /bin/mv -f "$STAGING/bridge.sha256" "$BUILD/bridge.sha256"
fi
if [[ "${1:-}" != "--native-only" ]]; then
    cd "$MACOS_ROOT/../gui"
    TIMEFORMAT='[package] Frontend build: %3R s'
    time bun run build
fi
