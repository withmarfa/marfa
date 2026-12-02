#!/bin/sh
# Install the `marfa` command line, the `marfa-server` program and, when the
# release carries it, the `cloudflared` tunnel connector, from a GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/withmarfa/marfa/main/scripts/install.sh | sh
#
# It picks the archive for this machine, checks it against the release's
# checksum file, checks GitHub's proof that Marfa's release workflow made the
# release, and puts the programs in one folder: the server looks for the
# connector beside itself, and runs it only once its owner links the instance
# to Marfa Cloud. Running it again installs the latest release over the last,
# or leaves the install as it is.
# Marfa runs on Macs with Apple silicon and on Linux, x86_64 and arm64.
#
#   MARFA_VERSION        a release such as 0.0.70; the latest when not set
#   MARFA_INSTALL_DIR    where the programs go; ~/.local/bin when not set
#   MARFA_REQUIRE_PROOF  1 refuses to install when the proof of origin cannot
#                        be checked; otherwise a machine with neither a
#                        signed-in GitHub CLI (`gh`, 2.68 or later) nor a
#                        recent `cosign` with `jq` installs on the checksum
#                        alone, and says so
#
# MARFA_DOWNLOAD_BASE replaces the release address, for the script's own tests.
# MARFA_SKIP_PROOF=1 skips the proof of origin, and only together with
# MARFA_DOWNLOAD_BASE: the release's own test installs files that GitHub attests
# only when the release publishes.
set -eu

repo="withmarfa/marfa"
say() { printf '%s\n' "$*"; }
fail() {
  printf 'marfa install: %s\n' "$*" >&2
  exit 1
}

command -v curl >/dev/null 2>&1 || fail "curl is not installed."
command -v tar >/dev/null 2>&1 || fail "tar is not installed."

# The archive's name for this machine.
case "$(uname -s)" in
  Darwin) os=darwin ;;
  Linux) os=linux ;;
  *) fail "$(uname -s) is not supported. Marfa runs on macOS and Linux." ;;
esac
arch=$(uname -m)
case "$os:$arch" in
  darwin:arm64 | darwin:aarch64) arch=arm64 ;;
  darwin:x86_64 | darwin:amd64)
    # A shell run under Rosetta on an Apple silicon Mac reports x86_64.
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then
      arch=arm64
    else
      fail "this is an Intel Mac, and Marfa has no build for it. It runs on Macs with Apple silicon and on Linux."
    fi
    ;;
  linux:x86_64 | linux:amd64) arch=x86_64 ;;
  linux:aarch64 | linux:arm64) arch=aarch64 ;;
  *) fail "$arch is not supported on $os." ;;
esac

# The release: named, or the latest, which GitHub answers with a redirect to
# its tag.
version="${MARFA_VERSION:-}"
if [ -z "$version" ]; then
  tag=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest") ||
    fail "could not ask GitHub for the latest release."
  version="${tag##*/v}"
fi
case "$version" in
  *[!0-9.]* | '' | .* | *. | *..*) fail "'$version' is not a release such as 0.0.70." ;;
esac

base="${MARFA_DOWNLOAD_BASE:-https://github.com/$repo/releases/download/v$version}"
archive="marfa-$version-$os-$arch.tar.gz"
sums="marfa-$version-checksums.txt"

dir="${MARFA_INSTALL_DIR:-$HOME/.local/bin}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

say "Downloading marfa $version for $os $arch..."
curl -fsSL -o "$work/$archive" "$base/$archive" 2>/dev/null ||
  fail "could not download $archive from $base. Check that release $version exists and carries it."
curl -fsSL -o "$work/$sums" "$base/$sums" 2>/dev/null ||
  fail "could not download $sums, so the archive cannot be checked. Nothing was installed."

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    fail "neither sha256sum nor shasum is installed, so the archive cannot be checked."
  fi
}

# The archive must match its line in the checksum file, exactly once.
expected=$(awk -v name="$archive" '$2 == name { print $1 }' "$work/$sums")
[ -n "$expected" ] || fail "$sums has no line for $archive. Nothing was installed."
[ "$(printf '%s\n' "$expected" | wc -l | tr -d ' ')" = 1 ] ||
  fail "$sums names $archive more than once. Nothing was installed."
actual=$(sha256_of "$work/$archive")
[ "$actual" = "$expected" ] ||
  fail "the checksum of $archive does not match the release's. Nothing was installed."

# The checksum file comes from the release it vouches for, so it shows the
# download is whole and says nothing about who made it. GitHub holds a signed
# proof that Marfa's release workflow, run for this tag on a runner GitHub
# hosts, made the checksum file and the archive. The server's own update holds
# a release to the same workflow and tag (updates/swap-proof-signer).
workflow=".github/workflows/release.yml"
tag="v$version"
issuer="https://token.actions.githubusercontent.com"
identity="https://github.com/$repo/$workflow@refs/tags/$tag"
check_command="gh attestation verify $sums --repo $repo --cert-identity $identity --cert-oidc-issuer $issuer --source-ref refs/tags/$tag --deny-self-hosted-runners"

refuse_proof() {
  fail "$1 Nothing was installed."
}

# A tool counts only if it can make the whole check: an older gh has no
# `attestation` command, and an older cosign cannot read GitHub's bundles.
gh_can_check() {
  command -v gh >/dev/null 2>&1 || return 1
  help=$(gh attestation verify --help 2>&1) || return 1
  for flag in --repo --cert-identity --cert-oidc-issuer --source-ref --deny-self-hosted-runners; do
    case "$help" in *"$flag"*) ;; *) return 1 ;; esac
  done
  [ -n "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ] || gh auth token >/dev/null 2>&1
}

cosign_can_check() {
  command -v cosign >/dev/null 2>&1 && command -v jq >/dev/null 2>&1 || return 1
  help=$(cosign verify-blob-attestation --help 2>&1) || return 1
  case "$help" in *--certificate-github-workflow-trigger*) ;; *) return 1 ;; esac
  newer=
  case "$help" in *--new-bundle-format*) newer=--new-bundle-format ;; esac
  if [ -z "$newer" ]; then
    # cosign 3 reads the new bundle format without the flag.
    major=$(cosign version 2>&1 | sed -n 's/^GitVersion:[[:space:]]*v\{0,1\}\([0-9]\{1,\}\).*/\1/p' | head -n 1)
    [ "${major:-0}" -ge 3 ] || return 1
  fi
}

verify_with_gh() {
  for file in "$sums" "$archive"; do
    gh attestation verify "$work/$file" --repo "$repo" \
      --cert-identity "$identity" --cert-oidc-issuer "$issuer" \
      --source-ref "refs/tags/$tag" --deny-self-hosted-runners >"$work/proof.log" 2>&1 ||
      return 1
  done
}

# GitHub's answer for the checksum file's digest, with the reasons the server
# gives (updates/swap-proof-refused): too many requests, no proof, anything else.
fetch_proofs() {
  digest=$(sha256_of "$work/$sums")
  status=$(curl -sSL -o "$work/attestations.json" -w '%{http_code}' \
    "https://api.github.com/repos/$repo/attestations/sha256:$digest?per_page=100" 2>"$work/proof.log") ||
    refuse_proof "the proof of who made release $version could not be fetched: $(tr '\n' ' ' <"$work/proof.log")"
  case "$status" in
    200) ;;
    403 | 429) refuse_proof "GitHub answered $status, which it does when this address has asked it too often. Try again later, or sign in with the GitHub CLI (gh auth login), which Marfa's install script then uses." ;;
    404) refuse_proof "GitHub has no proof that Marfa's release workflow made release $version's checksum file: the file was changed, or the release is older than 0.0.73, which has none." ;;
    *) refuse_proof "GitHub answered $status when asked for the proof of who made release $version." ;;
  esac
  jq -c '.attestations[].bundle' "$work/attestations.json" >"$work/bundles.jsonl" 2>"$work/proof.log" ||
    refuse_proof "GitHub's answer about release $version could not be read: $(tr '\n' ' ' <"$work/proof.log")"
}

verify_with_cosign() {
  fetch_proofs
  : >"$work/proof.log"
  while IFS= read -r bundle; do
    printf '%s\n' "$bundle" >"$work/bundle.json"
    held=1
    for file in "$sums" "$archive"; do
      # shellcheck disable=SC2086
      cosign verify-blob-attestation --bundle "$work/bundle.json" $newer \
        --type slsaprovenance1 \
        --certificate-oidc-issuer "$issuer" \
        --certificate-identity "$identity" \
        --certificate-github-workflow-repository "$repo" \
        --certificate-github-workflow-trigger push \
        "$work/$file" >"$work/proof.log" 2>&1 || {
        held=
        break
      }
    done
    [ -n "$held" ] && return 0
  done <"$work/bundles.jsonl"
  return 1
}

if [ "${MARFA_SKIP_PROOF:-}" = 1 ] && [ -n "${MARFA_DOWNLOAD_BASE:-}" ]; then
  say "Skipping the check of who made this release, as MARFA_SKIP_PROOF asks."
else
  tool=
  if gh_can_check; then
    tool=gh
  elif cosign_can_check; then
    tool=cosign
  fi
  case "$tool" in
    gh)
      say "Checking who made this release with the GitHub CLI..."
      verify_with_gh ||
        refuse_proof "GitHub's proof that Marfa's release workflow made release $version did not hold: $(tail -n 3 "$work/proof.log" | tr '\n' ' ')"
      ;;
    cosign)
      say "Checking who made this release with cosign..."
      verify_with_cosign ||
        refuse_proof "GitHub's proof that Marfa's release workflow made release $version did not hold: $(tail -n 3 "$work/proof.log" | tr '\n' ' ')"
      ;;
    *)
      none="this machine has neither the GitHub CLI (2.68 or later, signed in) nor a recent cosign with jq"
      if [ "${MARFA_REQUIRE_PROOF:-}" = 1 ]; then
        refuse_proof "who made release $version could not be checked, because $none, and MARFA_REQUIRE_PROOF is set."
      fi
      say "Warning: could not check who made this release, because $none."
      say "The archive matches the release's checksum file, which shows it is whole but not who made it."
      say "To check it yourself, download the release's checksum file and run:"
      say "  gh release download $tag --repo $repo --pattern '$sums'"
      say "  $check_command"
      ;;
  esac
fi

mkdir "$work/unpack"
tar -xzf "$work/$archive" -C "$work/unpack"
for program in marfa marfa-server; do
  [ -f "$work/unpack/$program" ] || fail "$archive holds no $program. Nothing was installed."
  chmod +x "$work/unpack/$program"
  reported=$("$work/unpack/$program" --version) ||
    fail "the downloaded $program does not run on this machine. Nothing was installed."
  [ "$reported" = "$program $version" ] ||
    fail "the downloaded $program reports '$reported', not '$program $version'. Nothing was installed."
done
# A release from before the connector shipped has none, and MARFA_VERSION can name one.
programs="marfa marfa-server"
if [ -f "$work/unpack/cloudflared" ]; then
  chmod +x "$work/unpack/cloudflared"
  "$work/unpack/cloudflared" --version >/dev/null 2>&1 ||
    fail "the downloaded cloudflared does not run on this machine. Nothing was installed."
  programs="$programs cloudflared"
fi

mkdir -p "$dir" || fail "could not make $dir. Choose another with MARFA_INSTALL_DIR."
# The connector may be one the person keeps here; a replaced one is said so.
replaced=
if [ -e "$dir/cloudflared" ] || [ -L "$dir/cloudflared" ]; then
  replaced=1
fi
# A copy beside each target and a rename, so a stop part-way leaves the old ones.
for program in $programs; do
  cp "$work/unpack/$program" "$dir/.$program.$$" || fail "could not write to $dir. Choose another with MARFA_INSTALL_DIR."
done
for program in $programs; do
  mv "$dir/.$program.$$" "$dir/$program"
done
say "Installed marfa $version and marfa-server $version to $dir."
case "$programs" in
  *cloudflared)
    if [ -n "$replaced" ]; then
      say "Installed cloudflared beside them, replacing the cloudflared that was in $dir."
    else
      say "Installed cloudflared beside them."
    fi
    say "Marfa does not run it unless you link this server to Marfa Cloud."
    ;;
esac

case ":$PATH:" in
  *":$dir:"*) ;;
  *)
    say ""
    say "$dir is not on your PATH. Add it to your shell's startup file:"
    say "  export PATH=\"$dir:\$PATH\""
    ;;
esac
say ""
say "Set up a server on this machine:"
say "  marfa server install"
