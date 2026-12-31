#!/usr/bin/env bash
# Proves that the programs in a release archive keep a directory in step with a folder: `marfa` adds a
# directory to a folder on `marfa-server`, pushes a note from it, and watches it in both directions.
#
#   prove-folder.sh <archive>
set -euo pipefail

# Shorter than the 600 seconds after which a watch reads every file, so only an event passes in time.
WAIT_SECONDS=60

# shellcheck source=archive-server.sh
source "$(dirname "$0")/archive-server.sh"
need awk jq openssl tar

tar -xzf "$1" -C "$state" marfa marfa-server
boot

client=(env -i HOME="$state" PATH="$PATH" MARFA_NO_KEYCHAIN=1)
said=
run() {
  local what=$1 code=0
  shift
  said=$("${client[@]}" "$state/marfa" "$@" 2> "$state/marfa.log") || code=$?
  [ "$code" = 0 ] || fail "$what exited with status $code."
  echo "$what: done"
}

jq -n --arg password "$(openssl rand -hex 16)" '{username: "folder", password: $password}' > "$state/claim.json"
run "setup claim" --socket "$control/marfa.sock" setup claim --stdin < "$state/claim.json"
run "keys create" --socket "$control/marfa.sock" keys create --json --label folder --source folder \
  --type-permission '*=write' --edge-permission '*=write' --metadata-permission '*=write' \
  --extension-permission '*=write' --profile-permission '*=read'
key=$(jq -er .key <<< "$said") || fail "keys create gave no key."
client+=(MARFA_API_URL="$url" MARFA_API_KEY="$key")

watching=
within() {
  local what=$1 deadline=$((SECONDS + WAIT_SECONDS))
  shift
  until "$@"; do
    [ -z "$watching" ] || kill -0 "$watching" 2> /dev/null || fail "The watch ended before this: $what."
    [ "$SECONDS" -lt "$deadline" ] || fail "Not within $WAIT_SECONDS seconds: $what."
    sleep 0.5
  done
  echo "$what"
}
# note <text>: the note on the server that holds the text, as `<id> <version>`.
note() {
  "${client[@]}" "$state/marfa" items list --json --type core.note 2> "$state/marfa.log" |
    jq -er --arg text "$1" '.data[] | select(.properties.body | contains($text)) | "\(.id) \(.version)"'
}
on_server() { note "$1" > /dev/null; }

home="$state/home"
run "folders create" folders create --title Proof --query '{"types":["core.note"]}'
run "folders add" folders add "$home" --folder Proof --yes
echo "sent by a push" > "$home/First.md"
run "folders push" folders push "$home"
within "a pushed note is on the server" on_server "sent by a push"

"${client[@]}" "$state/marfa" folders watch "$home" > "$state/watch.log" 2>&1 &
watching=$!

read -r id version <<< "$(note "sent by a push")"
run "items update" items update "$id" --version "$version" --prop body="changed on the server"
within "a change on the server reaches the file" grep -q "changed on the server" "$home/First.md"

# The watch has passed over the whole folder by now, so from here on it finds only what an event names.
echo "edited on disk" >> "$home/First.md"
within "an edit of the file reaches the server" on_server "edited on disk"

mkdir "$home/Later"
echo "written in a new directory" > "$home/Later/Second.md"
within "a file made with its directory reaches the server" on_server "written in a new directory"
echo "written after its directory" > "$home/Later/Third.md"
within "a file made later in that directory reaches the server" on_server "written after its directory"

stop "marfa folders watch" "$watching"
stop marfa-server "$server_pid"
echo "the programs added, pushed and watched a directory, and stopped with status 0"
