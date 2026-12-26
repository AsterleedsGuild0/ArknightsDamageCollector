#!/bin/bash
set -euo pipefail
TEST_ROOT="$(cd "$(dirname "$0")" && pwd)"
SOURCE_ROOT="$(cd "$TEST_ROOT/.." && pwd)"
TEST_OUTPUT="$(/usr/bin/mktemp -d "${TMPDIR:-/tmp}/arknights-ui-tests.XXXXXX")"
trap '/bin/rm -rf "$TEST_OUTPUT"' EXIT

/usr/bin/xcrun swiftc -O -swift-version 5 -target arm64-apple-macos13 \
    -framework AppKit \
    "$SOURCE_ROOT/LiveDiagnostic.swift" "$SOURCE_ROOT/DamageModel.swift" \
    "$SOURCE_ROOT/CaptureRecorder.swift" \
    "$SOURCE_ROOT/DPSApp.swift" \
    "$TEST_ROOT/TestSupport.swift" \
    "$TEST_ROOT/main.swift" \
    -o "$TEST_OUTPUT/UIControlsTests"
"$TEST_OUTPUT/UIControlsTests"
