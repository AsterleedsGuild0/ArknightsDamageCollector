#!/usr/bin/env bash
# Builds the Linux distribution into one folder: the Linux GUI, the overlay and the collector
# cross-compiled for Windows with llvm-mingw, libunwind.dll (which those two load),
# operators.json, the bundled operator name table (MAA's battle_data.json), and the licenses,
# including those of the dependencies built into the programs.
#
# Usage: scripts/dist-linux.sh [output-dir]   (default: dist/ in the repository)
#
# Needs rustup with cargo, Bun, curl, tar with xz, and the Tauri WebKitGTK prerequisites. Unless
# LLVM_MINGW names a toolchain, a pinned llvm-mingw is downloaded once, checked against its
# SHA-256, into ${XDG_CACHE_HOME:-~/.cache}/adc-toolchain. Keep the same checkout,
# Cargo target directory and Bun installation for repeat builds. Everything is built and
# downloaded before the output folder changes; each file is then replaced by rename.
set -euo pipefail

usage() { sed -n '2,12s/^# \{0,1\}//p' "$0"; }
case "${1:-}" in
-h | --help)
  usage
  exit 0
  ;;
esac
if [[ $# -gt 1 ]]; then
  usage >&2
  exit 2
fi
fail() {
  echo "dist-linux.sh: $*" >&2
  exit 1
}
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail "builds on Linux x86_64 only"

root=$(cd "$(dirname "$0")/.." && pwd)
out=$(realpath -m "${1:-$root/dist}")
target=x86_64-pc-windows-gnullvm
llvm_version=20261202
llvm_name=llvm-mingw-$llvm_version-ucrt-ubuntu-22.04-x86_64
llvm_sha256=a6e2251b0e80035795726afe6b8f5be7c095826ff28434188ce18c4b82f0802b
maa_sources=(
  https://raw.githubusercontent.com/MaaAssistantArknights/MaaResource/main
  https://cdn.jsdelivr.net/gh/MaaAssistantArknights/MaaResource@main
)
# maa <file in MaaResource> <output>
maa() {
  local source
  for source in "${maa_sources[@]}"; do
    curl -fsSL --retry 2 --max-time 120 -o "$2" "$source/$1" && return
    rm -f "$2"
  done
  fail "cannot download $1 from MaaResource"
}

for tool in rustup cargo bun curl tar xz sha256sum; do
  command -v "$tool" >/dev/null || fail "missing $tool"
done
bun "$root/gui/scripts/check-bun.js"

# llvm-mingw links the Windows builds and provides libunwind.dll.
if [[ -z ${LLVM_MINGW:-} ]]; then
  cache=${XDG_CACHE_HOME:-$HOME/.cache}/adc-toolchain
  LLVM_MINGW=$cache/$llvm_name
  if [[ ! -x $LLVM_MINGW/bin/x86_64-w64-mingw32-clang ]]; then
    mkdir -p "$cache"
    archive=$cache/$llvm_name.tar.xz.part
    echo "Downloading $llvm_name"
    curl -fL --retry 3 -o "$archive" \
      "https://github.com/mstorsjo/llvm-mingw/releases/download/$llvm_version/$llvm_name.tar.xz"
    echo "$llvm_sha256  $archive" | sha256sum -c --quiet || fail "checksum mismatch: $archive"
    tar -xJf "$archive" -C "$cache"
    rm "$archive"
  fi
fi
linker=$LLVM_MINGW/bin/x86_64-w64-mingw32-clang
unwind=$LLVM_MINGW/x86_64-w64-mingw32/bin/libunwind.dll
[[ -x $linker && -f $unwind ]] || fail "not an llvm-mingw toolchain: $LLVM_MINGW"

grep -qx "$target" < <(rustup target list --installed) || rustup target add "$target"

cd "$root"
cargo_output=$(cargo metadata --format-version 1 --no-deps --locked |
  bun -e 'import { resolve } from "node:path"; console.log(resolve((await Bun.stdin.json()).target_directory))')
# Tauri runs Cargo from gui/src-tauri. Share the target directory with the Windows builds.
export CARGO_TARGET_DIR="$cargo_output"
echo "Building the overlay and the collector for Windows"
PATH=$LLVM_MINGW/bin:$PATH CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=$linker \
  cargo build --locked --release --target "$target" \
  -p arknights-damage-collector -p arknights-damage-overlay
echo "Building the GUI"
(
  cd gui
  unset TAURI_CONFIG
  bun install --frozen-lockfile
  bun --bun run tauri build --ci --no-bundle --no-sign -- --locked
)

# Staged inside the output folder, so the renames below stay on one file system.
mkdir -p "$out"
stage=$(mktemp -d "$out/.dist-linux.XXXXXX")
trap 'rm -rf "$stage"' EXIT
cp "$cargo_output/$target/release/arknights-damage-overlay.exe" \
  "$cargo_output/$target/release/arknights-damage-collector.exe" \
  "$cargo_output/release/arknights-damage-gui" "$unwind" \
  "$root/LICENSE" "$root/THIRD-PARTY-NOTICES.txt" "$stage/"
# llvm-mingw's license covers libunwind.dll and the runtime linked into the Windows programs.
cp "$LLVM_MINGW/LICENSE.TXT" "$stage/LLVM-MINGW-LICENSE.txt"
host=$(rustc -vV | sed -n 's/^host: //p')
bun "$root/scripts/third-party-licenses.js" "$stage/THIRD-PARTY-LICENSES.txt" \
  "$target=arknights-damage-collector,arknights-damage-overlay" "$host=arknights-damage-gui"

echo "Downloading operators.json and its license"
maa resource/battle_data.json "$stage/operators.json"
maa LICENSE "$stage/MAA-OPERATORS-LICENSE.txt"
grep -q 'GNU AFFERO GENERAL PUBLIC LICENSE' "$stage/MAA-OPERATORS-LICENSE.txt" ||
  fail "the MAA license download is not the AGPL text"
# The same rules as the GUI and the overlay: at most 8 MiB, and at least one char_ entry with a
# name of at most 64 characters. Other entries are skipped there, so they do not fail the table.
# shellcheck disable=SC2016 # JavaScript, not shell, expands the template literal.
bun -e '
  const file = Bun.file(Bun.argv.at(-1));
  if (file.size > 8 * 1024 * 1024) throw new Error("operators.json is larger than 8 MiB");
  const data = JSON.parse(await file.text());
  const named = Object.entries(data.chars ?? {}).filter(
    ([key, entry]) =>
      key.startsWith("char_") &&
      typeof entry?.name === "string" &&
      entry.name !== "" &&
      [...entry.name].length <= 64,
  );
  if (named.length === 0) throw new Error("operators.json names no operator");
  console.log(`operators.json: ${named.length} operators`);
' "$stage/operators.json"

for file in "$stage"/*; do
  mv -f "$file" "$out/"
done
echo "Done: $out"
ls -l "$out"
