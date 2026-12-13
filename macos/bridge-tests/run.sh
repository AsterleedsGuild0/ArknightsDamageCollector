#!/bin/bash
set -euo pipefail
MACOS_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TEST_ROOT="$(/usr/bin/mktemp -d "${TMPDIR:-/tmp}/adc-native-tests.XXXXXX")"
trap '/bin/rm -rf "$TEST_ROOT"' EXIT
/usr/bin/xcrun swiftc -swift-version 5 -target arm64-apple-macos13 -framework AppKit -framework CryptoKit \
  "$MACOS_ROOT/RuntimeSupport.swift" "$MACOS_ROOT/LiveDiagnostic.swift" "$MACOS_ROOT/DamageModel.swift" "$MACOS_ROOT/CaptureRecorder.swift" \
  "$MACOS_ROOT/LivePresentation.swift" "$MACOS_ROOT/LiveSession.swift" "$MACOS_ROOT/bridge-tests/main.swift" \
  -o "$TEST_ROOT/tests"
"$TEST_ROOT/tests" "$MACOS_ROOT"
