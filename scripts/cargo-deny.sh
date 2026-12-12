#!/usr/bin/env bash
# Runs `cargo deny check` with the kinds it is given (advisories, bans, licenses,
# sources) for the core workspace and for the Swift crate, and fails if either fails.
set -uo pipefail

cd "$(dirname "$0")/../core"
status=0
cargo deny --locked check "$@" || status=1
cargo deny --locked --manifest-path bindings/swift/Cargo.toml --config deny.toml check "$@" || status=1
exit "${status}"
