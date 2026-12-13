#!/usr/bin/env bash
# Writes `covered=true` when a nightly dispatch of this workflow ran on `main`
# in the last 30 hours, so that the scheduled fallback does nothing.
# The dispatch is sent about 02:30 UTC and the fallback is set for 20:17, but
# GitHub starts a schedule hours late: 30 hours still covers a fallback that
# starts at 08:30 the next day, while a day with no dispatch is 41 hours old.
# A failure to look answers false: twice is better than never.
set -uo pipefail

: "${GITHUB_OUTPUT:?GITHUB_OUTPUT is not set}"
run_name="Nightly run"
window_seconds=$((30 * 60 * 60))

answer() {
  echo "covered=$1" >>"${GITHUB_OUTPUT}"
  exit 0
}

[[ "${GITHUB_EVENT_NAME:-}" == "schedule" ]] || answer false

repo=${GITHUB_REPOSITORY:-}
file=$(sed -nE 's#.*/\.github/workflows/([^/@]+)@.*#\1#p' <<<"${GITHUB_WORKFLOW_REF:-}")
if [[ -z "${repo}" || -z "${file}" ]]; then
  echo "Could not tell which workflow this is; running the night."
  answer false
fi

if ! runs=$(gh api "repos/${repo}/actions/workflows/${file}/runs?event=workflow_dispatch&branch=main&per_page=50"); then
  echo "Could not read the earlier runs; running the night."
  answer false
fi

if ! found=$(
  jq -r --arg name "${run_name}" --argjson window "${window_seconds}" '
    [.workflow_runs[]
      | select(.event == "workflow_dispatch" and .head_branch == "main" and .display_title == $name)
      | select(.conclusion == null or (.conclusion | IN("success", "failure", "timed_out")))
      | select((.created_at | fromdateiso8601) >= now - $window)
      | .html_url][0] // empty' <<<"${runs}"
); then
  echo "Could not read the earlier runs; running the night."
  answer false
fi

if [[ -n "${found}" ]]; then
  echo "A nightly dispatch ran in the last 30 hours: ${found}. This run does nothing."
  answer true
fi
echo "No nightly dispatch ran in the last 30 hours; running the night."
answer false
