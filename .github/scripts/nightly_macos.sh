#!/usr/bin/env bash
# The macOS side of publishing a nightly whose macOS jobs got no runner.
#
# GitHub gives a hosted job about 15 minutes to be picked up and then
# cancels it ("The job was not acquired by Runner of type hosted"). That
# says nothing about the code, so the nightly still ships, and the macOS
# packages of the previous nightly stay on the release. A macOS job that
# RAN and failed is a broken build and stops the publish.
#
#   nightly_macos.sh missing
#       Prints the architectures no runner picked up, one per line. Exits
#       1 when a macOS job ended any other way than success.
#       Needs GH_TOKEN, GITHUB_REPOSITORY, GITHUB_RUN_ID.
#
#   nightly_macos.sh carry <dir> <arch>...
#       Copies those architectures' packages, signatures included, from
#       the published nightly into <dir>, and prints the release-notes
#       line naming the commit each was built from. Run it before the
#       published release is deleted.
#
# The bare `.bin` is left behind on purpose. The in-app updater takes it as
# the sign that this commit was built for the Mac, whichever package it
# installs: next to a new commit the old one would be offered as that
# commit, install the old build and be offered again. Without it the
# updater reads "no new build for this Mac" (update.rs, `nightly_update`).

set -euo pipefail

repo="$GITHUB_REPOSITORY"

label_of() {
  case "$1" in
    aarch64) echo "Apple Silicon" ;;
    x86_64) echo "Intel" ;;
    *) echo "::error::unknown macOS architecture: $1" >&2; return 1 ;;
  esac
}

missing() {
  local jobs arch label state
  jobs=$(gh api "repos/$repo/actions/runs/$GITHUB_RUN_ID/jobs?per_page=100")
  for arch in aarch64 x86_64; do
    label=$(label_of "$arch")
    # No runner means none was ever assigned and no step ever ran.
    state=$(jq -r --arg name "macOS $label" '
      [.jobs[] | select(.name == $name)] as $found
      | if ($found | length) != 1 then "not found"
        else $found[0]
          | if .conclusion == "success" then "success"
            elif .conclusion == "cancelled" and (.runner_id // 0) == 0
              and ((.steps // []) | length) == 0 then "no runner"
            else (.conclusion // "unfinished") end
        end' <<< "$jobs")
    case "$state" in
      success) ;;
      "no runner")
        echo "::warning::macOS $label got no runner; its previous nightly stays published" >&2
        echo "$arch"
        ;;
      *)
        echo "::error::macOS $label: $state" >&2
        return 1
        ;;
    esac
  done
}

carry() {
  local dir="$1" previous arch label names name commit err
  shift
  err=$(mktemp)
  if ! previous=$(gh api "repos/$repo/releases/tags/nightly-latest" 2> "$err"); then
    # Only "there is no nightly yet" may go on: any other failure would
    # end with the packages deleted and nothing to put in their place.
    if grep -q "HTTP 404" "$err"; then
      echo "::warning::no published nightly to keep the macOS packages from" >&2
      return 0
    fi
    cat "$err" >&2
    return 1
  fi
  for arch in "$@"; do
    label=$(label_of "$arch")
    names=$(jq -r --arg stem "oryxis-nightly-macos-$arch." \
      '.assets[].name | select(startswith($stem)) | select(test("\\.bin(\\.release)?(\\.sig)?$") | not)' \
      <<< "$previous")
    if [ -z "$names" ]; then
      echo "::warning::the published nightly has no macOS $label package" >&2
      continue
    fi
    while IFS= read -r name; do
      gh release download nightly-latest --repo "$repo" --pattern "$name" --dir "$dir" >&2
    done <<< "$names"
    # Kept twice in a row, the packages are older than the release they
    # are taken from: its notes then name their commit.
    commit=$(jq -r --arg label "$label" '
      ((.body // "") | capture("\\*\\*macOS " + $label + ":\\*\\* built from `(?<sha>[0-9a-f]{40})`").sha)
      // .target_commitish' <<< "$previous")
    echo "- **macOS $label:** built from \`$commit\`, the last nightly with a build for it"
  done
}

command="${1:-}"
[ $# -gt 0 ] && shift
case "$command" in
  missing) missing ;;
  carry) carry "$@" ;;
  *) echo "usage: $0 missing | carry <dir> <arch>..." >&2; exit 2 ;;
esac
