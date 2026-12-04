#!/bin/bash
# Fails when a program names a test variable, so it was built with a test hook.
#
#   scripts/release/no-test-hooks.sh <program>
set -euo pipefail

[ $# -eq 1 ] && [ -f "$1" ] || {
  echo "usage: no-test-hooks.sh <program>" >&2
  exit 2
}

status=0
LC_ALL=C grep -aqF MARFA_TEST_ "$1" || status=$?
case $status in
  0)
    echo "no-test-hooks: $1 names a MARFA_TEST_ variable, so it was built with a test hook" >&2
    exit 1
    ;;
  1) echo "no-test-hooks: $1 names no test variable" ;;
  *) exit "$status" ;;
esac
