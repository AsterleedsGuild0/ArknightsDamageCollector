#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")" && pwd)"
if ! command -v bun >/dev/null 2>&1 && [[ -x "$HOME/.bun/bin/bun" ]]; then
    export PATH="$HOME/.bun/bin:$PATH"
fi
# Cargo watches MacOSRuntime recursively, including directory mtimes.
BUILD="$MACOS_ROOT/build/tauri"
mkdir -p "$BUILD"
STAGING="$(/usr/bin/mktemp -d "$BUILD/.runtime.XXXXXX")"
cleanup() {
    # Keep the last verified tree recoverable even if publication was interrupted.
    if [[ -d "$STAGING/previous" && ! -e "$BUILD/MacOSRuntime" ]]; then
        echo "Previous runtime retained at $STAGING/previous" >&2
    else
        /bin/rm -rf "$STAGING"
    fi
}
trap cleanup EXIT
NATIVE_OUT="$STAGING/MacOSRuntime"
mkdir -p "$NATIVE_OUT/Payload"
(umask 077; bun "$MACOS_ROOT/overlay-defaults.ts" > "$NATIVE_OUT/overlay-defaults.json")
TIMEFORMAT='[package] Reader checks, build, signing and resources: %3R s'
time /usr/bin/python3 "$MACOS_ROOT/package-runtime.py" "$MACOS_ROOT" "$NATIVE_OUT"
TIMEFORMAT='[package] Swift bridge (includes cache lookup and signing): %3R s'
time /usr/bin/python3 -B "$MACOS_ROOT/build_bridge.py" "$NATIVE_OUT/NativeBridge" \
  -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/InstanceLock.swift" "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayPlacement.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" \
  "$MACOS_ROOT/bridge/main.swift"
TIMEFORMAT='[package] Prepared runtime verification: %3R s'
time {
    /usr/bin/codesign --verify --strict "$NATIVE_OUT/NativeBridge"
    "$NATIVE_OUT/NativeBridge" --resources "$NATIVE_OUT" --check-existing
}
/usr/bin/python3 "$MACOS_ROOT/publish_runtime.py" "$STAGING"
if [[ -f "$STAGING/bridge.sha256" ]]; then
    /bin/mv -f "$STAGING/bridge.sha256" "$BUILD/bridge.sha256"
fi
if [[ "${1:-}" != "--native-only" ]]; then
    cd "$MACOS_ROOT/../gui"
    TIMEFORMAT='[package] Frontend build: %3R s'
    time bun run build
fi
