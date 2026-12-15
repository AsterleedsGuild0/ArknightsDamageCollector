#!/usr/bin/env bash
# Exercise the publisher offline. The simulated tag changes after the first upload.
set -euo pipefail
publisher=$(realpath "$(dirname "$0")/publish-release.sh")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export GH_REPO=example/collector GITHUB_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
printf 'windows' > ArknightsDamageCollector-aaaaaaaaaaaa-windows-x64.zip
printf 'linux' > ArknightsDamageCollector-aaaaaaaaaaaa-linux-x64-proton.tar.gz

# Use a file for state shared across the publisher's command substitutions.
gh() {
  local draft="repos/$GH_REPO/releases/42"
  if [[ $* == *'--method PATCH'* ]]; then echo publish >> requests; fi
  case "$2" in
    "repos/$GH_REPO/commits/"*)
      if [[ -s uploads ]]; then
        case $scenario in
          moved) echo bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb; return ;;
          deleted) return 1 ;;
        esac
      fi
      echo "$GITHUB_SHA" ;;
    "repos/$GH_REPO/releases")
      [[ $* == *'draft=true'* && $* == *"prerelease=$expected_pre"* ]] || return 1
      echo 42 ;;
    "https://uploads.github.com/$draft/assets?name="*)
      echo "${2##*=}" >> uploads ;;
    "$draft")
      case "$*" in
        *'--method PATCH'*)
          [[ $* == *'draft=false'* ]]
          if [[ $expected_pre == true ]]; then [[ $* == *'make_latest=false'* ]]; fi ;;
        *'--method DELETE'*) echo delete >> requests ;;
        *'--jq .draft'*) echo true ;;
        *) return 1 ;;
      esac ;;
    *) echo "Unexpected request: $*" >&2; return 1 ;;
  esac
}

export KIND GITHUB_REF_NAME GITHUB_REF
for KIND in release prerelease; do
  expected_pre=false
  GITHUB_REF_NAME=v1.2.3
  if [[ $KIND == prerelease ]]; then
    expected_pre=true
    GITHUB_REF_NAME=pre1.2.3
  fi
  GITHUB_REF="refs/tags/$GITHUB_REF_NAME"
  for scenario in unchanged moved deleted; do
    : > uploads
    : > requests
    set +e
    # shellcheck source=scripts/publish-release.sh
    (source "$publisher") > result.log 2>&1
    status=$?
    set -e
    if [[ $(wc -l < uploads) != 3 ]] ||
      [[ $scenario == unchanged && ($status != 0 || $(<requests) != publish) ]] ||
      [[ $scenario != unchanged && ($status == 0 || $(<requests) != delete) ]]; then
      echo "$KIND: $scenario failed (status $status, requests: $(<requests))" >&2
      cat result.log >&2
      exit 1
    fi
    echo "$KIND: $scenario passed"
  done
done
