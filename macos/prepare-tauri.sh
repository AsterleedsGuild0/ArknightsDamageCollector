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
/usr/bin/python3 "$MACOS_ROOT/package-runtime.py" "$MACOS_ROOT" "$NATIVE_OUT"
/usr/bin/xcrun swiftc -O -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/InstanceLock.swift" "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayPlacement.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" \
  "$MACOS_ROOT/bridge/main.swift" -o "$NATIVE_OUT/NativeBridge"
# Sign the new UI bridge independently; the reader was signed above without new entitlements.
/usr/bin/codesign --force --sign - --timestamp=none "$NATIVE_OUT/NativeBridge"
"$NATIVE_OUT/NativeBridge" --resources "$NATIVE_OUT" --check-existing
if [[ "${1:-}" != "--native-only" ]]; then
    cd "$MACOS_ROOT/../gui"
    bun run build
fi
