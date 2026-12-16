#!/usr/bin/env bash
# Run in the directory containing the three packages from this workflow run.
set -euo pipefail

prefix="ArknightsDamageCollector-${GITHUB_SHA:0:12}"
if [[ ${MACOS_SIGNED:-false} == true ]]; then
  signed_dmg="signed-macos/$prefix-macos-arm64.dmg"
  expected_sha="${MACOS_EXPECTED_SHA256:-}"
  if [[ ! $expected_sha =~ ^[0-9a-f]{64}$ ]]; then
    echo "::error::Missing or invalid MACOS_EXPECTED_SHA256 for signed macOS DMG." >&2
    exit 1
  fi
  actual_sha=$(sha256sum "$signed_dmg" | awk '{print $1}')
  if [[ $actual_sha != "$expected_sha" ]]; then
    echo "::error::Verified macOS DMG SHA-256 mismatch (expected $expected_sha, got $actual_sha)." >&2
    exit 1
  fi
  mv -f "$signed_dmg" "$prefix-macos-arm64.dmg"
fi
assets=(
  "$prefix-windows-x64.zip"
  "$prefix-linux-x64-proton.tar.gz"
  "$prefix-macos-arm64.dmg"
)
sha256sum "${assets[@]}" > SHA256SUMS.txt

repo="repos/$GH_REPO"
ref=$(jq -rn --arg ref "$GITHUB_REF" '$ref | @uri')
check_tag() {
  # The commits endpoint peels annotated tags as well as lightweight tags.
  local commit
  commit=$(gh api "$repo/commits/$ref" --jq .sha)
  if [[ $commit != "$GITHUB_SHA" ]]; then
    echo "::error::Tag moved from $GITHUB_SHA to $commit; refusing to publish stale packages." >&2
    exit 1
  fi
}

prerelease=false
publish_flags=()
if [[ $KIND == prerelease ]]; then
  prerelease=true
  publish_flags=(-f make_latest=false)
fi

create_flags=()
if [[ ${MACOS_SIGNED:-false} != true ]]; then
  macos_preview_note=$(cat <<'EOF'
> **macOS Apple Silicon Preview (Ad-hoc Signed):** `*-macos-arm64.dmg` requires Apple Silicon (macOS 13+) and an existing compatible local client (no game files are bundled or modified). Because this build is not yet Apple-notarized, macOS Gatekeeper may warn on first launch: drag the app into `/Applications`, then open **System Settings -> Privacy & Security -> Open Anyway**, or run `xattr -dr com.apple.quarantine "/Applications/Arknights Damage Collector.app"`.
>
> **macOS Apple Silicon 预览版（自签名）：** `*-macos-arm64.dmg` 仅支持 Apple Silicon（macOS 13+），且需配合本机已准备好的兼容客户端使用（安装包不含也不修改游戏文件）。因尚未经过 Apple 开发者公证，首次打开可能触发系统拦截：将应用拖入「应用程序」后，可在「系统设置 → 隐私与安全性」点击“仍要打开”，或在终端执行 `xattr -dr com.apple.quarantine "/Applications/Arknights Damage Collector.app"`。
EOF
)
  create_flags=(-f "body=$macos_preview_note")
fi

check_tag
id=$(gh api "$repo/releases" --method POST -f tag_name="$GITHUB_REF_NAME" \
  -f target_commitish="$GITHUB_SHA" -F draft=true -F prerelease="$prerelease" \
  -F generate_release_notes=true ${create_flags[@]+"${create_flags[@]}"} --jq .id)
release="$repo/releases/$id"
cleanup() {
  # A failed response to the last PATCH does not mean the release is still a draft.
  if [[ $(gh api "$release" --jq .draft) == true ]]; then
    gh api "$release" --method DELETE
  fi
}
trap cleanup EXIT

for asset in "${assets[@]}" SHA256SUMS.txt; do
  gh api "https://uploads.github.com/$release/assets?name=$asset" --method POST \
    -H 'Content-Type: application/octet-stream' --input "$asset" --silent
done

# A push or deletion during the uploads must not publish packages for the old tag.
check_tag
gh api "$release" --method PATCH -F draft=false ${publish_flags[@]+"${publish_flags[@]}"} --jq .html_url
trap - EXIT
