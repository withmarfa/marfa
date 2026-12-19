#!/usr/bin/env bash
# Holds a GitHub release to the files this run built: it must hold each of them, byte for byte,
# and no other file but the proof of their attestation.
#
#   hold-release.sh <version> <folder of this run's files> <empty folder to download into> <what to do when it does not hold>
set -euo pipefail
shopt -s nullglob dotglob

version="$1"
built="$2"
download="$3"
advice="$4"
proof="marfa-$version-checksums.txt.sigstore.json"

refuse() {
  echo "::error::$1 $advice" >&2
  exit 1
}

mkdir -p "$download"
gh release download "v$version" --dir "$download"
for file in "$built"/*; do
  name="${file##*/}"
  [ -f "$download/$name" ] || refuse "The release v$version holds no $name."
done
for file in "$download"/*; do
  name="${file##*/}"
  [ "$name" = "$proof" ] && continue
  [ -f "$built/$name" ] || refuse "The release v$version holds $name, which this run did not build."
  ours=$(sha256sum < "$built/$name")
  theirs=$(sha256sum < "$file")
  [ "$ours" = "$theirs" ] || refuse "The release v$version holds $name with SHA-256 ${theirs%% *}, and this run built it with ${ours%% *}."
done
