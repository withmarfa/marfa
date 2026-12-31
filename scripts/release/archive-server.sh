#!/usr/bin/env bash
# Sourced by the scripts that prove a release archive. It makes two throwaway folders, `$state` and
# `$control`. At the end it stops every program still running and removes both folders.
#
#   need <tool>...       fails where a tool is missing
#   boot                 starts `$state/marfa-server` and sets `$server_pid` and `$url`;
#                        its private socket is `$control/marfa.sock`
#   stop <name> <pid>    requires a clean stop within ten seconds
#   fail <message>       prints the message and the end of each log in `$state`

# The server refuses a socket folder reached through a symbolic link, as /tmp is on a Mac.
state=$(cd "$(mktemp -d /tmp/marfa-proof.XXXXXX)" && pwd -P)
control=$(cd "$(mktemp -d /tmp/marfa-proof-control.XXXXXX)" && pwd -P)
cleanup() {
  # shellcheck disable=SC2046
  kill -KILL $(jobs -p) 2> /dev/null || true
  rm -rf "$state" "$control"
}
trap cleanup EXIT

fail() {
  local log
  echo "::error::$1"
  for log in "$state"/*.log; do
    [ -f "$log" ] || continue
    echo "--- the end of $(basename "$log")"
    grep -iv -e 'setup code' -e 'recovery code' "$log" | tail -40 || true
  done
  exit 1
}

need() {
  local tool
  for tool in "$@"; do
    command -v "$tool" > /dev/null || fail "$tool is needed to prove an archive."
  done
}

boot() {
  local port=
  (
    cd "$state"
    exec env -i HOME="$state" PATH="$PATH" MARFA_PORT=0 MARFA_LISTEN_HOST=127.0.0.1 \
      MARFA_DATABASE_PATH="$state/marfa.db" MARFA_BLOB_PATH="$state/blobs" \
      MARFA_CONTROL_SOCKET="$control/marfa.sock" \
      MARFA_KEY_SALT="$(openssl rand -hex 32)" MARFA_AUTH_SECRET="$(openssl rand -hex 32)" \
      "$state/marfa-server"
  ) > "$state/server.log" 2>&1 &
  server_pid=$!
  for _ in $(seq 1 120); do
    port=$(awk 'match($0, /Marfa server listening on port [0-9]+/) { split(substr($0, RSTART, RLENGTH), w, " "); print w[6]; exit }' "$state/server.log")
    [ -n "$port" ] && break
    kill -0 "$server_pid" 2> /dev/null || fail "marfa-server ended before it listened."
    sleep 0.5
  done
  [ -n "$port" ] || fail "marfa-server did not listen within a minute."
  url="http://127.0.0.1:$port"
}

stop() {
  local code=0
  kill -TERM "$2"
  for _ in $(seq 1 20); do
    kill -0 "$2" 2> /dev/null || break
    sleep 0.5
  done
  if kill -0 "$2" 2> /dev/null; then fail "$1 did not stop within ten seconds of SIGTERM."; fi
  wait "$2" || code=$?
  [ "$code" = 0 ] || fail "$1 stopped with status $code, not 0."
}
