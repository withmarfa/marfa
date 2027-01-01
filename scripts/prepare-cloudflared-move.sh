#!/usr/bin/env bash
# Prepares a move to a newer cloudflared. The weekly `cloudflared-upkeep`
# workflow runs this.
# Usage: scripts/prepare-cloudflared-move.sh [--dry-run [--pinned VERSION]]
#
#   --dry-run          Do every lookup, download and check, and print the move;
#                      push, open and edit nothing.
#   --pinned VERSION   With --dry-run: decide as if VERSION were pinned, to try
#                      the move path.
#
# The environment: GH_TOKEN and GITHUB_REPOSITORY (owner/name).
set -euo pipefail

VERSION='^[0-9]{4}\.[0-9]{1,2}\.[0-9]+$'
BOT_NAME="github-actions[bot]"
BOT_EMAIL="41898282+github-actions[bot]@users.noreply.github.com"

fail() {
  echo "prepare-cloudflared-move: $*" >&2
  exit 1
}

dry_run=false
pinned=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) dry_run=true ;;
    --pinned)
      [[ $# -ge 2 ]] || fail "--pinned needs a version"
      pinned=$2
      shift
      ;;
    *) fail "unknown argument: $1" ;;
  esac
  shift
done
[[ -z ${pinned} ]] || ${dry_run} || fail "--pinned is only for a dry run"

: "${GH_TOKEN:?GH_TOKEN is not set}"
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}

root=$(git rev-parse --show-toplevel)
pin=scripts/release/cloudflared.txt
bundle=scripts/release/cloudflared-licences.txt

# The updater works on a copy, so a dry run leaves the checkout as it was.
work=$(mktemp -d)
trap 'rm -rf "${work}"' EXIT
cp -R "${root}/scripts" "${work}/scripts"
# shellcheck source=release/cloudflared-pins.sh
source "${work}/scripts/release/cloudflared-pins.sh"

current=${pinned:-$(pin_of version)}
[[ ${current} =~ ${VERSION} ]] || fail "the pinned version is $(printf '%q' "${current}"), not YYYY.M.N"

release=$(gh api repos/cloudflare/cloudflared/releases/latest)
newest=$(jq -er '.tag_name' <<<"${release}")
[[ ${newest} =~ ${VERSION} ]] || fail "the newest cloudflared release is $(printf '%q' "${newest}"), not YYYY.M.N"
published=$(jq -er '.published_at | fromdateiso8601 | strftime("%Y-%m-%d")' <<<"${release}")

echo "Pinned: ${current}"
echo "Newest: ${newest} (released ${published})"

if [[ ${newest} == "${current}" ]]; then
  echo "The pin is current. Nothing to do."
  exit 0
fi
[[ $(printf '%s\n' "${current}" "${newest}" | sort -V | tail -n 1) == "${newest}" ]] ||
  fail "the pinned ${current} is newer than Cloudflare's latest, ${newest}: find out whether Cloudflare withdrew it"

"${work}/scripts/update-cloudflared.sh"
[[ $(pin_of version) == "${newest}" ]] || fail "the newest release changed while the move was prepared; run again"

branch="automation/cloudflared-${newest}"
title="Move cloudflared to ${newest}"

body="${work}/body.md"
cat >"${body}" <<EOF
## Summary

Every release carries \`cloudflared\`, so the pin follows Cloudflare's stable releases. The pin and the license bundle for ${newest} are ready on a branch.

## Context

- Pinned: \`${current}\`.
- Newest: [\`${newest}\`](https://github.com/cloudflare/cloudflared/releases/tag/${newest}), released ${published}.
- Branch: [\`${branch}\`](https://github.com/${repo}/tree/${branch}).
- Open the pull request: https://github.com/${repo}/compare/main...${branch}?expand=1
- The branch changes \`${pin}\` and \`${bundle}\`. Each download matched the digest that GitHub gives for it.

## Acceptance criteria

- The pull request from the branch closes this issue, passes \`Full CI\`, and merges no sooner than a day after the release, so that a bad release can be withdrawn first.
- **Signing team.** CI on Linux cannot check Apple's signature. On a Mac with Go, on the branch, this passes for all three targets, and holds the macOS program to the \`team\` in \`${pin}\`: \`MARFA_FETCH_REAL=1 pnpm exec vitest run ci/release-archives.test.ts -t "pinned release, downloaded"\`. If the team differs, find out why before you change \`team\`.
- **What the server relies on.** The new program, started as \`core/marfa-server/src/app/cloud/connector_guard.rs\` starts it (\`tunnel --no-autoupdate --metrics <address> run --token-file <file>\`) with a made-up token, takes those flags, answers 503 on \`/ready\` at that address, and prints one of the refusals that \`REFUSALS\` in \`connector.rs\` beside it names. To get the program, run \`scripts/release/fetch-cloudflared.sh aarch64-apple-darwin <folder>\` with a nonempty \`NOTICES.txt\` in the folder, then \`codesign --force --sign - <folder>/cloudflared\`. A made-up token is the base64 of JSON that holds \`a\` (32 hexadecimal digits), \`t\` (a UUID) and \`s\` (the base64 of 32 bytes).
- **Licenses.** CI checks that each Go module has a license text, not what the text says. If the \`licence\` line of \`${pin}\` changed, read the new \`LICENSE\`: \`scripts/release/fetch-cloudflared.sh\` always names it Apache-2.0. In \`${bundle}\`, read each license that is new or changed, and confirm that a release can carry it.
- Cloudflare's [release notes](https://github.com/cloudflare/cloudflared/blob/${newest}/RELEASE_NOTES) since ${current} name no change that an owner has to act on, such as a new host to allow through a firewall. Say in the pull request what you found.

## Out of scope

- Other pins and dependencies.

## Notes

GitHub Actions cannot open the pull request in this repository, and one opened with the workflow's token would start no CI. The weekly check never rewrites a branch that it pushed, so commits that the move needs can go on this one. When a newer release appears, the check rewrites this issue for it. Copy any commits that the move still needs from an older \`automation/cloudflared-\` branch to the new one, then close the older pull request and delete its branch.
EOF

echo
echo "Branch: ${branch}"
echo "Issue: ${title}"
echo
echo "Pin diff:"
diff -u --label "a/${pin}" --label "b/${pin}" "${root}/${pin}" "${work}/${pin}" || [[ $? -eq 1 ]]
if cmp -s "${root}/${bundle}" "${work}/${bundle}"; then
  echo "License bundle: unchanged."
else
  echo "License bundle: changed."
fi
echo
echo "Issue body:"
cat "${body}"
echo

# Only an issue that a workflow opened is edited: anyone can open one with this title.
open=$(
  gh issue list --repo "${repo}" --state open --limit 100 --app github-actions \
    --search '"Move cloudflared to" in:title' --json number,title |
    jq -r '[.[] | select(.title | startswith("Move cloudflared to "))][0] // empty | "\(.number) \(.title)"'
) || fail "could not list the open issues"
open_title=${open#* }
open=${open%% *}

if ${dry_run}; then
  echo "Dry run: would push ${branch} and ${open:+edit issue }${open:-open the issue}."
  exit 0
fi

# A pushed branch is left as it is: someone may have added commits to finish the move.
status=0
git -C "${root}" ls-remote --exit-code origin "refs/heads/${branch}" >/dev/null || status=$?
case ${status} in
  0) echo "${branch} is already pushed." ;;
  2)
    cp "${work}/${pin}" "${root}/${pin}"
    cp "${work}/${bundle}" "${root}/${bundle}"
    git -C "${root}" switch --quiet --force-create "${branch}"
    git -C "${root}" add -- "${pin}" "${bundle}"
    GIT_AUTHOR_NAME=${BOT_NAME} GIT_AUTHOR_EMAIL=${BOT_EMAIL} \
      GIT_COMMITTER_NAME=${BOT_NAME} GIT_COMMITTER_EMAIL=${BOT_EMAIL} \
      git -C "${root}" commit --quiet -m "build(deps): move cloudflared to ${newest}"
    git -C "${root}" push origin "HEAD:refs/heads/${branch}"
    ;;
  *) fail "could not look for ${branch} on origin" ;;
esac

if [[ -n ${open} ]]; then
  # Before the edit, which GitHub notifies nobody of and which changes the title this goes by.
  if [[ ${open_title} != "${title}" ]]; then
    gh issue comment "${open}" --repo "${repo}" --body "Cloudflare released ${newest}. This issue now covers it."
  fi
  gh issue edit "${open}" --repo "${repo}" --title "${title}" --body-file "${body}"
  echo "Edited issue ${open}."
else
  gh issue create --repo "${repo}" --title "${title}" --label ci --body-file "${body}"
fi
