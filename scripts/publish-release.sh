#!/usr/bin/env bash
# Run in the directory containing the two packages from this workflow run.
set -euo pipefail

prefix="ArknightsDamageCollector-${GITHUB_SHA:0:12}"
assets=("$prefix-windows-x64.zip" "$prefix-linux-x64-proton.tar.gz")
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
check_tag
id=$(gh api "$repo/releases" --method POST -f tag_name="$GITHUB_REF_NAME" \
  -f target_commitish="$GITHUB_SHA" -F draft=true -F prerelease="$prerelease" \
  -F generate_release_notes=true --jq .id)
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
gh api "$release" --method PATCH -F draft=false "${publish_flags[@]}" --jq .html_url
trap - EXIT
