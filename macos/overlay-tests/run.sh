#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OVERLAY_TEST_ROOT="$(/usr/bin/mktemp -d "${TMPDIR:-/tmp}/adc-overlay-tests.XXXXXX")"
trap '/bin/rm -rf "$OVERLAY_TEST_ROOT"' EXIT
bun "$MACOS_ROOT/overlay-defaults.ts" > "$OVERLAY_TEST_ROOT/overlay-defaults.json"
/usr/bin/xcrun swiftc -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/LivePresentation.swift" \
  "$MACOS_ROOT/OverlayConfiguration.swift" "$MACOS_ROOT/OverlayPlacement.swift" "$MACOS_ROOT/OverlayModel.swift" "$MACOS_ROOT/OverlayDrawing.swift" \
  "$MACOS_ROOT/OverlayCamera.swift" "$MACOS_ROOT/OverlayWindows.swift" "$MACOS_ROOT/overlay-tests/Docking.swift" \
  "$MACOS_ROOT/overlay-tests/CurveStyles.swift" "$MACOS_ROOT/overlay-tests/main.swift" -o "$OVERLAY_TEST_ROOT/tests"
"$OVERLAY_TEST_ROOT/tests" "$OVERLAY_TEST_ROOT/overlay-defaults.json"
/usr/bin/xcrun clang -target arm64-apple-macos13 -O1 -g -fsanitize=undefined -fno-sanitize-recover=undefined \
  -fobjc-arc -Wno-deprecated-declarations -framework Foundation "$MACOS_ROOT/CollectorTests.m" -o "$OVERLAY_TEST_ROOT/collector-tests"
"$OVERLAY_TEST_ROOT/collector-tests"
