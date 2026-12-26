#!/usr/bin/env bash
# Checks the proofs of origin of the newest withmarfa/marfa and withmarfa/plugins
# releases with this checkout's `marfa-proof`, and exits 1 when either fails.
# `release-proofs.yml` runs it each day: a refusal there warns that servers,
# command lines and apps already released may refuse every new release too.
#
# It asks only github.com, and the host github.com serves release files from,
# with no token. Under GitHub Actions, what failed is also the step's output
# `failures`, one line each.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
files_host=release-assets.githubusercontent.com
most_bytes=$((4 << 20))
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
: >"$work/failures"

# A refusal can quote what was downloaded, so only printable text on one line is kept.
fail() {
  local line
  line=$(printf '%s' "${1:0:1500}" | LC_ALL=C tr -c '\040-\176' ' ')
  echo "- ${line//##[/# # [}" | tee -a "$work/failures"
}

# Sets `reply` to the status and the redirect, which it does not follow, or to why there is neither.
ask() {
  local try
  for try in 1 2 3 4; do
    [[ $try == 1 ]] || sleep $((try * 5))
    if reply=$(curl -q --silent --show-error --proto '=https' --max-time 60 --max-filesize "$most_bytes" \
      --output "$2" --write-out '%{http_code} %{redirect_url}' "$1" 2>"$work/curl.log"); then
      case $reply in "200 "* | "302 "*) return 0 ;; esac
      reply="the host answered ${reply%% *}"
    else
      reply=$(<"$work/curl.log")
    fi
  done
  return 1
}

download() {
  ask "$1" "$2" || return 1
  [[ $reply != "200 "* ]] || return 0
  if [[ $reply != "302 https://$files_host/"* ]]; then
    reply="github.com redirected it to a host that is not $files_host"
    return 1
  fi
  ask "${reply#302 }" "$2" || return 1
  [[ $reply == "200 "* ]] || {
    reply="$files_host redirected it again"
    return 1
  }
}

# check <repository> <source> <proof> <file the proof names>, with VERSION for the release's version in either name.
check() {
  local address=https://github.com/$1/releases version name said code
  if ! ask "$address/latest" /dev/null; then
    fail "$1: the newest release could not be found: $reply"
    return
  fi
  if ! [[ $reply =~ ^302\ "$address"/tag/v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
    fail "$1: the newest release could not be found: $address/latest does not lead to a release"
    return
  fi
  version=${BASH_REMATCH[1]}
  local proof=${3/VERSION/$version} file=${4/VERSION/$version}
  mkdir "$work/$2"
  for name in "$proof" "$file"; do
    if ! download "$address/download/v$version/$name" "$work/$2/$name"; then
      fail "$1 v$version: $name could not be downloaded: $reply"
      return
    fi
  done
  code=0
  said=$(cd "$root/core" && cargo run --quiet --locked -p marfa-proof --example check -- \
    "$2" "$version" "$work/$2/$proof" "$work/$2/$file" 2>&1) || code=$?
  case $code in
    0) echo "$1 v$version: $said" ;;
    1) fail "$1 v$version: $proof was refused: $said" ;;
    *) fail "$1 v$version: $proof could not be checked: $said" ;;
  esac
}

(cd "$root/core" && cargo build --quiet --locked -p marfa-proof --example check)
check withmarfa/marfa marfa marfa-VERSION-checksums.txt.sigstore.json marfa-VERSION-checksums.txt
check withmarfa/plugins plugins attestation.sigstore.json checksums.txt

[[ -s $work/failures ]] || exit 0
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
  # Every line starts with a hyphen, so none can end the value early.
  {
    echo "failures<<END"
    cat "$work/failures"
    echo END
  } >>"$GITHUB_OUTPUT"
fi
exit 1
