#!/usr/bin/env bash
# Exercise the publisher offline. The simulated tag changes after the first upload.
set -euo pipefail
publisher=$(realpath "$(dirname "$0")/publish-release.sh")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export GH_REPO=example/collector GITHUB_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
archive_prefix="ArknightsDamageCollector-aaaaaaaaaaaa"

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
      if [[ $MACOS_SIGNED == true ]]; then
        [[ $* != *'body='* ]] || return 1
      else
        [[ $* == *'body='* && $* == *'xattr -dr com.apple.quarantine'* ]] || return 1
      fi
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

export KIND GITHUB_REF_NAME GITHUB_REF MACOS_SIGNED MACOS_EXPECTED_SHA256
for MACOS_SIGNED in false true; do
  for KIND in release prerelease; do
    expected_pre=false
    GITHUB_REF_NAME=v1.2.3
    if [[ $KIND == prerelease ]]; then
      expected_pre=true
      GITHUB_REF_NAME=pre1.2.3
    fi
    GITHUB_REF="refs/tags/$GITHUB_REF_NAME"
    for scenario in unchanged moved deleted; do
      rm -rf signed-macos SHA256SUMS.txt
      printf 'windows' > "$archive_prefix-windows-x64.zip"
      printf 'linux' > "$archive_prefix-linux-x64-proton.tar.gz"
      printf 'macos-adhoc' > "$archive_prefix-macos-arm64.dmg"
      MACOS_EXPECTED_SHA256=""
      if [[ $MACOS_SIGNED == true ]]; then
        mkdir -p signed-macos
        printf 'macos-notarized' > "signed-macos/$archive_prefix-macos-arm64.dmg"
        MACOS_EXPECTED_SHA256=$(sha256sum "signed-macos/$archive_prefix-macos-arm64.dmg" | awk '{print $1}')
      fi
      : > uploads
      : > requests
      set +e
      # shellcheck source=scripts/publish-release.sh
      (source "$publisher") > result.log 2>&1
      status=$?
      set -e
      expected_mac='macos-adhoc'
      if [[ $MACOS_SIGNED == true ]]; then
        expected_mac='macos-notarized'
      fi
      if [[ $(wc -l < uploads | tr -d '[:space:]') != 4 ]] ||
        [[ $(<"$archive_prefix-macos-arm64.dmg") != "$expected_mac" ]] ||
        ! sha256sum -c SHA256SUMS.txt >/dev/null 2>&1 ||
        [[ $scenario == unchanged && ($status != 0 || $(<requests) != publish) ]] ||
        [[ $scenario != unchanged && ($status == 0 || $(<requests) != delete) ]]; then
        echo "signed=$MACOS_SIGNED $KIND: $scenario failed (status $status, requests: $(<requests))" >&2
        cat result.log >&2
        exit 1
      fi
      echo "signed=$MACOS_SIGNED $KIND: $scenario passed"
    done
  done
done

# Reject signed releases when the verified DMG digest is missing or mismatched.
MACOS_SIGNED=true
KIND=release
expected_pre=false
GITHUB_REF_NAME=v1.2.3
GITHUB_REF="refs/tags/$GITHUB_REF_NAME"
scenario=unchanged
for bad_case in missing mismatch; do
  rm -rf signed-macos SHA256SUMS.txt
  mkdir -p signed-macos
  printf 'windows' > "$archive_prefix-windows-x64.zip"
  printf 'linux' > "$archive_prefix-linux-x64-proton.tar.gz"
  printf 'macos-adhoc' > "$archive_prefix-macos-arm64.dmg"
  printf 'macos-notarized' > "signed-macos/$archive_prefix-macos-arm64.dmg"
  if [[ $bad_case == missing ]]; then
    MACOS_EXPECTED_SHA256=""
  else
    MACOS_EXPECTED_SHA256="0000000000000000000000000000000000000000000000000000000000000000"
  fi
  : > uploads
  : > requests
  set +e
  # shellcheck source=scripts/publish-release.sh
  (source "$publisher") > result.log 2>&1
  status=$?
  set -e
  if [[ $status == 0 || -s uploads || -s requests ]]; then
    echo "signed digest $bad_case unexpectedly passed (status $status)" >&2
    cat result.log >&2
    exit 1
  fi
  echo "signed digest $bad_case rejected as expected"
done
