#!/usr/bin/env bash
# Add release signatures to what was published before there were any
# (sign-published.yml). Three steps, so that the one holding the signing
# key does not touch the network and the ones on the network never see it:
#
#   fetch <app tag>   download the app release's assets and every binary
#                     the plugin catalog names, into work/
#   sign              write work/app/<asset>.release.sig, and `release`
#                     into each row of plugins/<provider>.json
#   check             fail if a catalog row is still without one
#
# Nothing is signed on the word of the download: the signer only signs a
# binary that already carries our signature over its bytes (`--already`),
# and a plugin's must match the hash in the catalog tracked in git.
set -euo pipefail

SIGNER="${SIGNER:-./target/release/oryxis-plugin-signer}"

# One line per catalog binary: catalog file, version index, binary index.
rows() {
  for catalog in plugins/*.json; do
    jq -r --arg f "$catalog" '.versions | to_entries[] | .key as $v
      | .value.binaries | to_entries[] | "\($f) \($v) \(.key)"' "$catalog"
  done
}

fetch() {
  mkdir -p work/app work/plugins
  echo "$1" > work/app.tag
  # The updater never downloads the offline bundles or debug symbols.
  gh release view "$1" --json assets --jq '.assets[].name' \
    | grep -v -e offline -e -debug > work/app.assets
  while read -r name; do
    gh release download "$1" --pattern "$name" --dir work/app
  done < work/app.assets
  local n=0
  while read -r catalog v b; do
    curl -sSfL --retry 3 -o "work/plugins/$n" \
      "$(jq -r ".versions[$v].binaries[$b].url" "$catalog")"
    n=$((n + 1))
  done < <(rows)
}

release_of() { grep '^release_b64' | awk '{print $3}'; }

sign() {
  local version n=0 row
  version="$(sed 's/^v//' work/app.tag)"
  for sig in work/app/*.sig; do
    case "$sig" in *.release.sig) continue ;; esac
    local asset="${sig%.sig}"
    "$SIGNER" sign "$asset" --already "$sig" --product oryxis \
      --version "$version" --target "$(basename "$asset")" > work/out
    echo "$version $(release_of < work/out)" > "$asset.release.sig"
  done
  while read -r catalog v b; do
    row="$(jq -c ".versions[$v].binaries[$b]" "$catalog")"
    echo "$(jq -r .sha256 <<<"$row")  work/plugins/$n" | sha256sum -c --quiet
    jq -r .signature <<<"$row" > work/sig
    "$SIGNER" sign "work/plugins/$n" --already work/sig \
      --product "$(jq -r .provider_id "$catalog")" \
      --version "$(jq -r ".versions[$v].version" "$catalog")" \
      --target "$(jq -r '"\(.os)-\(.arch)"' <<<"$row")" > work/out
    jq --arg r "$(release_of < work/out)" \
      ".versions[$v].binaries[$b].release = \$r" "$catalog" > work/catalog
    cp work/catalog "$catalog"
    n=$((n + 1))
  done < <(rows)
}

check() {
  local missing=0
  while read -r catalog v b; do
    jq -e ".versions[$v].binaries[$b].release | length > 0" "$catalog" >/dev/null \
      || { echo "::error::$catalog: a binary has no release signature"; missing=1; }
  done < <(rows)
  return "$missing"
}

"$@"
