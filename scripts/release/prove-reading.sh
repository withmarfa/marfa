#!/usr/bin/env bash
# Proves the reading of the `marfa-server` in a release archive. Two checks:
#
# 1. Over HTTP: a text file, a PDF and a picture each end up with their text.
# 2. Over the reader's internal protocol: the program as its own reading child must
#    report the full sandbox, which the server does not report. This check moves with
#    core/marfa-enrichment/src/isolated/wire.rs.
#
#   prove-reading.sh <archive> <fixtures-folder>
set -euo pipefail

archive="$1"
fixtures=$(cd "$2" && pwd -P)

READING_SECONDS=240

# shellcheck source=archive-server.sh
source "$(dirname "$0")/archive-server.sh"
need curl jq openssl tar

tar -xzf "$archive" -C "$state" marfa-server
server="$state/marfa-server"
chmod +x "$server"

prove_sandbox() {
  local picture="$fixtures/sentence.png" phrase="Marfa reads this sentence upright."
  local request said code frame answer text
  request=$(jq -cn --argjson len "$(wc -c < "$picture" | tr -d ' ')" \
    '{mime: "image/png", len: $len, max_text_chars: 1000000, max_inflated_bytes: 67108864,
      time_budget_ms: 45000, ocr: {languages: "eng+deu+fra+spa", data_dir: null}}')
  # The child's file size limit is zero, so output to a file would kill it: its
  # error output goes through a pipe to `cat`.
  said=$(
    (
      exec 0< "$picture"
      cd /
      exec env -i "$server" --marfa-enrichment-child 60000 1073741824 "$request"
    ) 2> >(cat > "$state/child-stderr")
    printf '\nexit %s' "$?"
  )
  code=${said##*$'\n'exit }
  said=${said%$'\n'exit *}

  frame=${said%%$'\n'*}
  jq -e '. == {sandbox: "full"}' <<< "$frame" > /dev/null 2>&1 ||
    fail "The reading child's first output was '${said:0:300}' (exit status $code), not the full sandbox."
  echo "sandbox: the reading child reported the full sandbox"
  [ "$code" = 0 ] || fail "The reading child exited with status $code, not 0: ${said:0:300}"
  answer=${said#*$'\n'}
  text=$(jq -ser 'if length == 1 then .[0].reading.text // error("no reading") else error("\(length) answers") end' <<< "$answer" 2> /dev/null) ||
    fail "The reading child gave no reading: ${answer:0:300} (its error output: $(tail -c 300 "$state/child-stderr" 2> /dev/null))"
  grep -qF -- "$phrase" <<< "$text" || fail "The reading child read '${text:0:200}', which lacks '$phrase'. Its answer: ${answer:0:300}"
  echo "sandbox: the reading child read: ${text:0:60}"
}
prove_sandbox

sentence="$state/sentence.txt"
printf 'the quokka ledger, page one' > "$sentence"

boot

reply="$state/reply"
request="$state/request.json"
status=

send() {
  local what=$1 accepted=$2 code=0 detail
  shift 2
  status=$(curl -sS --max-time 60 -o "$reply" -w '%{http_code}' "$@") || code=$?
  [ "$code" = 0 ] || fail "$what: curl exited with status $code and no HTTP status."
  if ! [[ $status =~ ^($accepted)$ ]]; then
    detail=$(jq -r '.error.message? // .message? // empty' "$reply" 2> /dev/null | head -c 300 || true)
    [ -n "$detail" ] || detail=$(head -c 200 "$reply" | tr -d '\000-\037')
    fail "$what: HTTP $status: $detail"
  fi
}
socket() {
  local what=$1 accepted=$2
  shift 2
  send "$what" "$accepted" --unix-socket "$control/marfa.sock" -H 'Content-Type: application/json' "$@"
}

jq -n --arg password "$(openssl rand -hex 16)" \
  '{username: "reading", password: $password}' > "$request"
socket "The claim on the private socket" '2[0-9][0-9]' -X POST --data-binary "@$request" http://localhost/_control/setup/claim

jq -n '{label: "reading", source: "reading", permissions: ["instance.maintain"],
  type_permissions: {"*": "write"}, extension_permissions: {"*": "write"},
  edge_permissions: {"*": "write"}, metadata_permissions: {"*": "write"},
  profile_permissions: {"*": "read"}}' > "$request"
socket "Minting a key on the private socket" '2[0-9][0-9]' -X POST --data-binary "@$request" http://localhost/keys
key=$(jq -er .key "$reply") || fail "The private socket minted no key."

api() {
  local what=$1 accepted=$2
  shift 2
  send "$what" "$accepted" -H "Authorization: Bearer $key" "$@"
}

upload() {
  local hash
  api "$4: the upload" '2[0-9][0-9]' -X POST -H "Content-Type: $2" --data-binary "@$1" "$url/blobs"
  hash=$(jq -er .hash "$reply") || fail "$4: the upload gave no hash."
  jq -n --arg type "$3" --arg hash "$hash" --arg mime "$2" --arg title "$4" \
    '{type: $type, tier: "library", properties: {blob_ref: $hash, mime_type: $mime, title: $title}}' > "$request"
  api "$4: the item" '2[0-9][0-9]' -X POST -H 'Content-Type: application/json' --data-binary "@$request" "$url/items"
  uploaded=$(jq -er .item.id "$reply") || fail "$4: the item came back with no id."
}

names=("text file" "PDF" "picture")
phrases=("the quokka ledger, page one" "quokkapdf" "Marfa reads this sentence upright.")
ids=()
upload "$sentence" text/plain core.file "a text file"
ids+=("$uploaded")
upload "$fixtures/sample.pdf" application/pdf core.file "a PDF"
ids+=("$uploaded")
upload "$fixtures/sentence.png" image/png core.file.image "a picture"
ids+=("$uploaded")

# Automatic reading and a manual sweep share the work and may meet mid-run (409), so judge the text the files end up with.
last_sweep="no sweep ran"
deadline=$((SECONDS + READING_SECONDS))
while :; do
  pending=()
  for index in 0 1 2; do
    api "Reading the ${names[index]}" 200 "$url/items/${ids[index]}"
    text=$(jq -r '.item.properties.extracted_text // ""' "$reply")
    if [ -z "$text" ]; then
      pending+=("${names[index]}")
    elif ! grep -qF -- "${phrases[index]}" <<< "$text"; then
      fail "The ${names[index]} gave '${text:0:200}', which lacks '${phrases[index]}'."
    fi
  done
  [ ${#pending[@]} -eq 0 ] && break
  [ "$SECONDS" -lt "$deadline" ] ||
    fail "After $READING_SECONDS seconds the files without text were: ${pending[*]} (the last sweep: $last_sweep)."

  api "The reading sweep" '200|409' --max-time 240 -X POST "$url/housekeeping/enrichment-sweep/run"
  if [ "$status" = 409 ]; then
    last_sweep="a run was already in progress"
  else
    last_sweep=$(jq -c '{outcome, result, error}' "$reply")
    [ "$(jq -r .outcome "$reply")" = succeeded ] || fail "The reading sweep ended badly: $last_sweep"
  fi
  sleep 2
done
for index in 0 1 2; do
  api "Reading the ${names[index]}" 200 "$url/items/${ids[index]}"
  text=$(jq -r '.item.properties.extracted_text' "$reply")
  echo "the ${names[index]} read: ${text:0:60}"
done

stop marfa-server "$server_pid"
echo "marfa-server read all three files and stopped with status 0"
