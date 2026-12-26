#!/usr/bin/env bash
# Reports a failed nightly run. The `report-failure` job of each scheduled
# workflow runs this, after a job of the workflow failed or was cancelled. A job
# that reaches its `timeout-minutes` ends as cancelled, so a cancelled job is
# reported as "cancelled or timed out". A workflow that can say what it found
# passes it in REPORT_DETAIL, which can hold text from a download.
set -euo pipefail

: "${GH_TOKEN:?GH_TOKEN is not set}"
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}
workflow=${GITHUB_WORKFLOW:?GITHUB_WORKFLOW is not set}
run_id=${GITHUB_RUN_ID:?GITHUB_RUN_ID is not set}
sha=${GITHUB_SHA:?GITHUB_SHA is not set}
run_url="${GITHUB_SERVER_URL:-https://github.com}/${repo}/actions/runs/${run_id}"
title="Nightly failed: ${workflow}"

failed=$(
  gh run view "${run_id}" --repo "${repo}" --json jobs |
    jq -r '[.jobs[]
      | select(.conclusion == "failure" or .conclusion == "cancelled")
      | "- " + .name + ": " + (if .conclusion == "failure" then "failed" else "cancelled or timed out" end)]
      | join("\n")'
)
if [[ -z "${failed}" ]]; then
  failed="- None ended as failed or cancelled. The run itself may have been stopped."
fi

detail=${REPORT_DETAIL:-}
if [[ -n "${detail}" ]]; then
  # Indented under a paragraph, plain text is a code block, which nothing in it can end.
  failed+=$'\n\nWhat the run found:\n\n'
  failed+=$(printf '%s' "${detail:0:4000}" | LC_ALL=C tr -cd '\n\040-\176' | sed 's/^/    /')
fi

# The search matches words, not the whole title, so only an exact title counts.
open=$(
  gh issue list --repo "${repo}" --state open --limit 100 \
    --search "\"${title}\" in:title" --json number,title |
    jq -r --arg title "${title}" '[.[] | select(.title == $title)][0].number // empty'
)

if [[ -n "${open}" ]]; then
  gh issue comment "${open}" --repo "${repo}" --body "The nightly run failed again: ${run_url}

Commit: \`${sha}\`

Jobs that failed or were cancelled:

${failed}"
  echo "Commented on issue ${open}."
  exit 0
fi

body=$(mktemp)
trap 'rm -f "${body}"' EXIT
cat >"${body}" <<EOF
## Summary

The nightly run of the ${workflow} workflow failed, or a job in it was cancelled or timed out. The cause is not known yet.

## Context

- Run: ${run_url}
- Commit: \`${sha}\`
- Jobs that failed or were cancelled:

${failed}

## Acceptance criteria

- The nightly run passes.

## Out of scope

- Jobs that passed in this run.

## Notes

This issue was opened by the workflow. Each later failure of the nightly run comments here until the issue is closed.
EOF

gh issue create --repo "${repo}" --title "${title}" \
  --label needs-triage --label ci --body-file "${body}"
