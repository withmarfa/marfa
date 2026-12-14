#!/bin/sh
# Installs `marfa`, `marfa-server` and, when the release carries it, `cloudflared`.
#
#   curl -fsSL https://raw.githubusercontent.com/withmarfa/marfa/main/scripts/install.sh | sh
#
#   MARFA_VERSION        a release such as 0.0.70; the latest when not set
#   MARFA_INSTALL_DIR    where the programs go; ~/.local/bin when not set
#   MARFA_REQUIRE_PROOF  1 refuses to install when the proof of origin cannot
#                        be checked; otherwise a machine with neither a
#                        signed-in GitHub CLI (`gh`, 2.68 or later) nor a
#                        recent `cosign` installs on the checksum alone, and
#                        says so
#
# MARFA_DOWNLOAD_BASE and MARFA_SKIP_PROOF=1 are for the script's own tests.
set -eu

repo="withmarfa/marfa"
say() { printf '%s\n' "$*"; }
fail() {
  printf 'marfa install: %s\n' "$*" >&2
  exit 1
}

command -v curl >/dev/null 2>&1 || fail "curl is not installed."
command -v tar >/dev/null 2>&1 || fail "tar is not installed."

case "$(uname -s)" in
  Darwin) os=darwin ;;
  Linux) os=linux ;;
  *) fail "$(uname -s) is not supported. Marfa runs on macOS and Linux." ;;
esac
arch=$(uname -m)
case "$os:$arch" in
  darwin:arm64 | darwin:aarch64) arch=arm64 ;;
  darwin:x86_64 | darwin:amd64)
    # Under Rosetta, uname reports x86_64 on an Apple silicon Mac.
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

expected=$(awk -v name="$archive" '$2 == name { print $1 }' "$work/$sums")
[ -n "$expected" ] || fail "$sums has no line for $archive. Nothing was installed."
[ "$(printf '%s\n' "$expected" | wc -l | tr -d ' ')" = 1 ] ||
  fail "$sums names $archive more than once. Nothing was installed."
actual=$(sha256_of "$work/$archive")
[ "$actual" = "$expected" ] ||
  fail "the checksum of $archive does not match the release's. Nothing was installed."

# The checksum file comes from the release it vouches for, so it shows the download is whole and says nothing about who made it.
workflow=".github/workflows/release.yml"
tag="v$version"
issuer="https://token.actions.githubusercontent.com"
identity="https://github.com/$repo/$workflow@refs/tags/$tag"
check_command="gh attestation verify $sums --repo $repo --cert-identity $identity --cert-oidc-issuer $issuer --source-ref refs/tags/$tag --deny-self-hosted-runners"

refuse_proof() {
  fail "$1 Nothing was installed."
}

# An older gh has no `attestation` command, and an older cosign cannot read GitHub's bundles.
gh_can_check() {
  command -v gh >/dev/null 2>&1 || return 1
  help=$(gh attestation verify --help 2>&1) || return 1
  for flag in --repo --cert-identity --cert-oidc-issuer --source-ref --deny-self-hosted-runners; do
    case "$help" in *"$flag"*) ;; *) return 1 ;; esac
  done
  [ -n "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ] || gh auth token >/dev/null 2>&1
}

cosign_can_check() {
  command -v cosign >/dev/null 2>&1 || return 1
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

fetch_proof() {
  proof="marfa-$version-checksums.txt.sigstore.json"
  status=$(curl -sSL -o "$work/$proof" -w '%{http_code}' "$base/$proof" 2>"$work/proof.log") ||
    refuse_proof "the proof of who made release $version could not be downloaded: $(tr '\n' ' ' <"$work/proof.log")"
  case "$status" in
    200) ;;
    # curl reports 000 for the file:// base the script's tests use.
    000) case "$base" in file://*) ;; *) refuse_proof "GitHub answered $status when asked for $proof." ;; esac ;;
    404) refuse_proof "release $version has no proof file ($proof), so cosign cannot check who made it. Releases before 0.0.126 have none. Check it with the GitHub CLI (gh auth login, then run this script again), or install a newer release." ;;
    *) refuse_proof "GitHub answered $status when asked for $proof." ;;
  esac
  [ -s "$work/$proof" ] || refuse_proof "the proof file $proof of release $version is empty."
}

verify_with_cosign() {
  fetch_proof
  : >"$work/proof.log"
  for file in "$sums" "$archive"; do
    # shellcheck disable=SC2086
    cosign verify-blob-attestation --bundle "$work/$proof" $newer \
      --type slsaprovenance1 \
      --certificate-oidc-issuer "$issuer" \
      --certificate-identity "$identity" \
      --certificate-github-workflow-repository "$repo" \
      --certificate-github-workflow-trigger push \
      "$work/$file" >"$work/proof.log" 2>&1 ||
      return 1
  done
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
      none="this machine has neither the GitHub CLI (2.68 or later, signed in) nor a recent cosign"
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
programs="marfa marfa-server"
if [ -f "$work/unpack/cloudflared" ]; then
  chmod +x "$work/unpack/cloudflared"
  "$work/unpack/cloudflared" --version >/dev/null 2>&1 ||
    fail "the downloaded cloudflared does not run on this machine. Nothing was installed."
  programs="$programs cloudflared"
fi

mkdir -p "$dir" || fail "could not make $dir. Choose another with MARFA_INSTALL_DIR."
replaced=
if [ -e "$dir/cloudflared" ] || [ -L "$dir/cloudflared" ]; then
  replaced=1
fi
# A copy beside each target and a rename, so a stop part-way leaves the old ones.
for program in $programs; do
  cp "$work/unpack/$program" "$dir/.$program.$$" || fail "could not write to $dir. Choose another with MARFA_INSTALL_DIR."
done
# `marfa server upgrade` puts the replaced programs back when the new release refuses the database,
# and removes them once it has moved the install. A set an earlier run kept stays, since the
# install still runs that one until it is upgraded.
served() {
  for file in "$HOME"/Library/LaunchAgents/so.marfa.server.*.plist \
    "${XDG_CONFIG_HOME:-$HOME/.config}"/systemd/user/marfa-*.service \
    /etc/systemd/system/marfa-*.service; do
    [ -f "$file" ] && grep -qF "$dir/marfa" "$file" &&
      grep -Eq '<string>run</string>|"run"' "$file" && return 0
  done
  return 1
}
kept=
if served; then
  if [ ! -f "$dir/.marfa-server.replaced" ] || [ ! -f "$dir/.marfa.replaced" ]; then
    rm -f "$dir/.marfa.replaced" "$dir/.marfa-server.replaced" "$dir/.cloudflared.replaced"
    if [ -f "$dir/marfa" ] && [ -f "$dir/marfa-server" ] &&
      [ "$("$dir/marfa-server" --version 2>/dev/null)" != "marfa-server $version" ]; then
      kept=1
      for program in $programs; do
        [ -f "$dir/$program" ] || continue
        ln -P "$dir/$program" "$dir/.$program.replaced" 2>/dev/null ||
          cp -p "$dir/$program" "$dir/.$program.replaced" 2>/dev/null ||
          kept=
      done
      if [ -z "$kept" ]; then
        rm -f "$dir/.marfa.replaced" "$dir/.marfa-server.replaced" "$dir/.cloudflared.replaced"
        say "Warning: could not keep the programs being replaced in $dir, so if this release refuses your server's database, \`marfa server upgrade\` cannot put them back."
      fi
    fi
  fi
else
  rm -f "$dir/.marfa.replaced" "$dir/.marfa-server.replaced" "$dir/.cloudflared.replaced"
fi
for program in $programs; do
  mv "$dir/.$program.$$" "$dir/$program"
done
say "Installed marfa $version and marfa-server $version to $dir."
if [ -n "$kept" ]; then
  say "Kept the programs it replaced beside them, as .marfa.replaced and the like: \`marfa server upgrade\` puts them back if $version refuses your server's database, and removes them once it has upgraded the server."
fi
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
