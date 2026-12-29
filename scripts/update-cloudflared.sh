#!/usr/bin/env bash
# Refreshes the release pin and licence bundle from the latest stable upstream release.
set -euo pipefail
here=$(cd "$(dirname "$0")/release" && pwd)
source "$here/cloudflared-pins.sh"

case "${1:-}" in
  ""|--check) ;;
  *) echo "usage: update-cloudflared.sh [--check]" >&2; exit 2 ;;
esac

release=$(gh api repos/cloudflare/cloudflared/releases/latest)
version=$(jq -er 'select(.draft == false and .prerelease == false) | .tag_name | select(test("^[0-9]{4}\\.[0-9]+\\.[0-9]+$"))' <<< "$release")
current=$(pin_of version)
if [[ "${1:-}" == --check ]]; then
  if [[ "$version" != "$current" ]]; then
    echo "::error::Pinned cloudflared $current differs from the latest stable $version. Run scripts/update-cloudflared.sh."
    exit 1
  fi
  echo "cloudflared $current is current."
  exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
hash() { shasum -a 256 "$1" | cut -d' ' -f1; }
get() { curl --fail --silent --show-error --location --retry 2 --retry-all-errors --output "$2" "$1"; }

get "https://raw.githubusercontent.com/cloudflare/cloudflared/$version/LICENSE" "$work/LICENSE"
awk '/^#/ || /^$/' "$pins_file" > "$work/pin"
printf 'version %s\nlicence %s\nteam %s\n' "$version" "$(hash "$work/LICENSE")" "$(pin_of team)" >> "$work/pin"
while read -r target asset; do
  digest=$(jq -er --arg asset "$asset" '[.assets[] | select(.name == $asset) | .digest] | select(length == 1) | .[0] | select(test("^sha256:[0-9a-f]{64}$"))' <<< "$release")
  get "https://github.com/cloudflare/cloudflared/releases/download/$version/$asset" "$work/$asset"
  actual=$(hash "$work/$asset")
  [[ "$digest" == "sha256:$actual" ]] || { echo "Wrong digest for $asset" >&2; exit 1; }
  program=$actual
  if [[ "$asset" == *.tgz ]]; then
    unpack_cloudflared "$work/$asset" "$work/$target"
    program=$(hash "$work/$target/cloudflared")
  fi
  printf 'download %s %s %s %s\n' "$target" "$asset" "$actual" "$program" >> "$work/pin"
done < <(awk '$1 == "download" {print $2, $3}' "$pins_file")
MARFA_CLOUDFLARED_PINS="$work/pin" MARFA_CLOUDFLARED_DOWNLOADS="file://$work" \
  "$here/cloudflared-licences.sh" "$work/licences"
printf 'dependencies %s\n' "$(hash "$work/licences")" >> "$work/pin"
bundle="$here/cloudflared-licences.txt"
# Stage on the destination filesystem. Only one updater may replace this pair at a time.
stage="$here/.cloudflared-update"
mkdir "$stage"
finish() {
  # A staged pin and a moved bundle mean the second rename did not commit.
  if [[ -e "$stage/pin" && ! -e "$stage/licences" ]]; then
    if [[ -e "$stage/old-licences" ]]; then
      mv -f "$stage/old-licences" "$bundle" || {
        echo "Restore the previous licence bundle from $stage/old-licences." >&2
        exit 1
      }
    else
      rm -f "$bundle"
    fi
  fi
  rm -rf "$stage" "$work"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
cp "$work/licences" "$stage/licences"
cp "$work/pin" "$stage/pin"
if [[ -e "$bundle" ]]; then
  ln "$bundle" "$stage/old-licences"
fi
mv -f "$stage/licences" "$bundle"
mv -f "$stage/pin" "$pins_file"
echo "Updated cloudflared to $version."
