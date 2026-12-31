#!/usr/bin/env bash
# Benchmark entrypoint: gates on the collector suite (cross-built, run under Wine), the overlay
# suite and the GUI settings tests, then prints the offline battle read-load metrics.
set -euo pipefail
cd "$(dirname "$0")"

toolchain=${LLVM_MINGW:-$HOME/.cache/adc-toolchain/llvm-mingw-20261202-ucrt-ubuntu-22.04-x86_64}
target=x86_64-pc-windows-gnullvm
export PATH=$toolchain/bin:$PATH
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=$toolchain/bin/x86_64-w64-mingw32-clang
export WINEDEBUG=-all

collector_exe=$(cargo test --locked --offline --target "$target" -p arknights-damage-collector --no-run \
  --message-format=json-render-diagnostics |
  jq -r 'select(.reason == "compiler-artifact" and .executable != null) | .executable' | tail -n 1)
[[ -n $collector_exe ]] || { echo "no collector test executable" >&2; exit 1; }
cp "$toolchain/x86_64-w64-mingw32/bin/libunwind.dll" "$(dirname "$collector_exe")/"

log=$(mktemp)
trap 'rm -f "$log"' EXIT
if ! wine "$collector_exe" -q >"$log" 2>&1; then
  grep -E 'panicked|FAILED|failures:|test result' "$log" >&2 || cat "$log" >&2
  exit 1
fi
grep 'test result' "$log" >&2

cargo test --locked --offline -q -p arknights-damage-overlay >"$log" 2>&1 ||
  { cat "$log" >&2; exit 1; }
(cd gui && bun test tests/live.test.js >"$log" 2>&1) || { cat "$log" >&2; exit 1; }

# Decoder read-load benchmark (`battle::tests::bench::battle_read_load`) now lives in the
# standalone `AsterleedsGuild0/adc-core` crate; run it directly there when benchmarking decoder changes.
