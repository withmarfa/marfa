import { execFileSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { afterAll, describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");
const WORKFLOWS = join(ROOT, ".github", "workflows");
const SCRIPT = join(ROOT, "scripts", "report-nightly-failure.sh");

const REPORT = "report-failure";
const NOT_REPORTED = new Set(["codeql.yml"]);

interface Step {
  name?: string;
  uses?: string;
  run?: string;
  env?: Record<string, string>;
  with?: Record<string, string | boolean>;
}
interface Job {
  needs?: string | string[];
  if?: string;
  "runs-on"?: string;
  permissions?: Record<string, string>;
  steps: Step[];
}
interface Workflow {
  name: string;
  on: Record<string, unknown>;
  permissions?: Record<string, string>;
  jobs: Record<string, Job>;
}

const TAIL = "(failure() || contains(needs.*.result, 'cancelled')) }}";
const SCHEDULE_ONLY = `\${{ github.event_name == 'schedule' && ${TAIL}`;
const WITH_DISPATCH = `\${{ (github.event_name == 'schedule' || inputs.nightly) && ${TAIL}`;

// A maintainer's scheduler starts these three with `nightly=true`; the schedule is the fallback.
const NIGHTLY_BY_DISPATCH = new Set(["benchmarks.yml", "ci.yml", "core.yml"]);

const DETAIL: Record<string, string> = {
  "release-proofs.yml": "${{ needs.check.outputs.failures }}",
};

function fires(
  condition: string,
  event: string,
  results: string[],
  nightly = false,
): boolean {
  const body = condition.replace(/^\$\{\{\s*|\s*\}\}$/g, "");
  const js = body
    .replace(/github\.event_name/g, JSON.stringify(event))
    .replace(/inputs\.nightly/g, String(nightly))
    .replace(/failure\(\)/g, String(results.includes("failure")))
    .replace(
      /contains\(needs\.\*\.result,\s*'([a-z]+)'\)/g,
      (_, wanted: string) => String(results.includes(wanted)),
    )
    .replace(/'schedule'/g, JSON.stringify("schedule"));
  const steps: [RegExp, (...parts: string[]) => string][] = [
    [/"([^"]*)"\s*==\s*"([^"]*)"/, (_, a, b) => String(a === b)],
    [/!\s*(true|false)\b/, (_, a) => String(a !== "true")],
    [/\(\s*(true|false)\s*\)/, (_, a) => a],
    [
      /\b(true|false)\s*&&\s*(true|false)\b/,
      (_, a, b) => String(a === "true" && b === "true"),
    ],
    [
      /(?<!&&\s*)\b(true|false)\s*\|\|\s*(true|false)\b(?!\s*&&)/,
      (_, a, b) => String(a === "true" || b === "true"),
    ],
  ];
  let expression = js.trim();
  for (;;) {
    const step = steps.find(([pattern]) => pattern.test(expression));
    if (!step) break;
    expression = expression.replace(step[0], step[1]).trim();
  }
  if (expression !== "true" && expression !== "false") {
    throw new Error(`Cannot evaluate: ${body}`);
  }
  return expression === "true";
}

const workflows = readdirSync(WORKFLOWS)
  .filter((file) => /\.ya?ml$/.test(file))
  .map((file) => ({
    file,
    workflow: parse(readFileSync(join(WORKFLOWS, file), "utf8")) as Workflow,
  }));

const scheduled = workflows.filter(
  ({ file, workflow }) => "schedule" in workflow.on && !NOT_REPORTED.has(file),
);

describe("the job that reports a failed scheduled run", () => {
  it("covers every scheduled workflow but CodeQL's, and finds them rather than passing over none", () => {
    expect(scheduled.map(({ file }) => file).sort()).toEqual([
      "advisories.yml",
      "benchmarks.yml",
      "cache-upkeep.yml",
      "ci.yml",
      "cloudflared-upkeep.yml",
      "core.yml",
      "pdfium-upkeep.yml",
      "release-proofs.yml",
    ]);
    expect(
      workflows.find(({ file }) => file === "codeql.yml")?.workflow.on,
    ).toHaveProperty("schedule");
  });

  describe.each(scheduled)("$file", ({ file, workflow }) => {
    const { jobs } = workflow;
    const report = jobs[REPORT];
    const dispatched = NIGHTLY_BY_DISPATCH.has(file);

    it("has it, last, waiting for every other job but the Full CI gate", () => {
      expect(report).toBeDefined();
      expect(Object.keys(jobs).at(-1)).toBe(REPORT);
      expect([report?.needs ?? []].flat().sort()).toEqual(
        Object.keys(jobs)
          .filter((id) => id !== REPORT && id !== "gate")
          .sort(),
      );
      for (const [id, job] of Object.entries(jobs)) {
        expect([job.needs ?? []].flat(), id).not.toContain(REPORT);
      }
    });

    it("runs after a failed or cancelled job, and only for a schedule or a nightly dispatch, so no pull request run can open an issue", () => {
      expect(report?.if).toBe(dispatched ? WITH_DISPATCH : SCHEDULE_ONLY);
    });

    it("reports a job that timed out, which GitHub ends as cancelled, and a failed one, and nothing else", () => {
      const condition = report?.if ?? "";
      const before = "${{ failure() && github.event_name == 'schedule' }}";
      expect(fires(before, "schedule", ["success", "cancelled"])).toBe(false);
      expect(fires(before, "schedule", ["success", "failure"])).toBe(true);
      expect(fires(before, "workflow_dispatch", ["failure"], true)).toBe(false);

      expect(fires(condition, "schedule", ["success", "cancelled"])).toBe(true);
      expect(fires(condition, "schedule", ["skipped", "cancelled"])).toBe(true);
      expect(fires(condition, "schedule", ["success", "failure"])).toBe(true);
      expect(fires(condition, "schedule", ["failure", "cancelled"])).toBe(true);
      expect(fires(condition, "schedule", ["success", "skipped"])).toBe(false);
      for (const event of ["push", "pull_request", "workflow_dispatch"]) {
        for (const results of [["failure"], ["cancelled"], ["success"]]) {
          expect(fires(condition, event, results), event).toBe(false);
        }
      }
      for (const [results, expected] of [
        [["success", "failure"], true],
        [["success", "cancelled"], true],
        [["skipped", "cancelled"], true],
        [["success", "skipped"], false],
      ] as const) {
        expect(
          fires(condition, "workflow_dispatch", [...results], true),
          results.join(),
        ).toBe(dispatched && expected);
      }
    });

    it("is not cancelled by a newer run on a schedule, which would end a night unreported", () => {
      const { concurrency } = workflow as Workflow & {
        concurrency?: { "cancel-in-progress"?: boolean | string };
      };
      expect([
        undefined,
        false,
        "${{ github.event_name == 'pull_request' }}",
      ]).toContain(concurrency?.["cancel-in-progress"]);
    });

    it("may write issues and read the run, and nothing else", () => {
      expect(report?.permissions).toEqual({
        contents: "read",
        actions: "read",
        issues: "write",
      });
      expect(report?.["runs-on"]).toBe("ubuntu-latest");
    });

    it("runs the script with the workflow's own token", () => {
      const steps = report?.steps ?? [];
      const call = steps.at(-1);
      expect(call?.run).toBe("scripts/report-nightly-failure.sh");
      expect(call?.env).toEqual({
        GH_TOKEN: "${{ github.token }}",
        ...(file in DETAIL && { REPORT_DETAIL: DETAIL[file] }),
      });
      const checkout = steps.find((step) =>
        step.uses?.startsWith("actions/checkout"),
      );
      expect(checkout?.with).toMatchObject({
        "persist-credentials": false,
        "sparse-checkout": "scripts/report-nightly-failure.sh",
      });
      expect(steps).toHaveLength(2);
    });
  });

  it("is the only place any workflow can write an issue, but the jobs that prepare a move, and no workflow grants it for the whole run", () => {
    const holders = workflows.flatMap(({ file, workflow }) => [
      ...(workflow.permissions?.issues === undefined
        ? []
        : [`${file}: workflow`]),
      ...Object.entries(workflow.jobs)
        .filter(([, job]) => job.permissions?.issues !== undefined)
        .map(([id]) => `${file}: ${id}`),
    ]);
    expect(holders.sort()).toEqual(
      [
        ...scheduled.map(({ file }) => `${file}: ${REPORT}`),
        "cloudflared-upkeep.yml: prepare",
        "pdfium-upkeep.yml: prepare",
      ].sort(),
    );
  });
});

describe("scripts/report-nightly-failure.sh", () => {
  const scratch = mkdtempSync(join(tmpdir(), "nightly-report-"));
  afterAll(() => {
    rmSync(scratch, { recursive: true, force: true });
  });

  function fakeGh(name: string): { bin: string; dir: string } {
    const dir = join(scratch, name);
    const bin = join(dir, "bin");
    mkdirSync(bin, { recursive: true });
    const gh = join(bin, "gh");
    writeFileSync(
      gh,
      [
        "#!/bin/bash",
        'echo "$*" >> "$FAKE_DIR/calls"',
        'if [ "${FAKE_FAIL:-}" = "$1 $2" ]; then echo "gh: HTTP 500" >&2; exit 1; fi',
        'case "$1 $2" in',
        '  "issue list") printf "%s" "$FAKE_ISSUES" ;;',
        '  "run view") printf "%s" "$FAKE_JOBS" ;;',
        '  "issue create")',
        "    while [ $# -gt 0 ]; do",
        '      if [ "$1" = --body-file ]; then cp "$2" "$FAKE_DIR/body"; fi',
        "      shift",
        "    done",
        '    echo "https://github.com/withmarfa/marfa/issues/9999" ;;',
        '  "issue comment") ;;',
        '  *) echo "unexpected: $*" >&2; exit 97 ;;',
        "esac",
        "",
      ].join("\n"),
    );
    chmodSync(gh, 0o755);
    return { bin, dir };
  }

  const JOBS = JSON.stringify({
    jobs: [
      { name: "Classify changes", conclusion: "success" },
      { name: "Core checks (Linux)", conclusion: "failure" },
      { name: "Rust contract on macOS (cli)", conclusion: "failure" },
      { name: "Restore drill", conclusion: "skipped" },
      { name: "Report a failed night", conclusion: null },
    ],
  });

  function run(
    name: string,
    fake: Record<string, string> = {},
    env: Record<string, string> = {},
  ): { status: number; calls: string[]; body: string; output: string } {
    const { bin, dir } = fakeGh(name);
    let status = 0;
    let output: string;
    try {
      output = execFileSync("bash", [SCRIPT], {
        env: {
          PATH: `${bin}:${process.env.PATH ?? ""}`,
          FAKE_DIR: dir,
          FAKE_JOBS: JOBS,
          FAKE_ISSUES: "[]",
          GH_TOKEN: "test-token",
          GITHUB_REPOSITORY: "withmarfa/marfa",
          GITHUB_WORKFLOW: "CI",
          GITHUB_RUN_ID: "424242",
          GITHUB_SERVER_URL: "https://github.com",
          GITHUB_SHA: "0123456789abcdef0123456789abcdef01234567",
          ...fake,
          ...env,
        },
        stdio: "pipe",
        encoding: "utf8",
      });
    } catch (error) {
      const failed = error as {
        status: number;
        stdout: string;
        stderr: string;
      };
      status = failed.status;
      output = failed.stdout + failed.stderr;
    }
    const read = (file: string): string => {
      try {
        return readFileSync(join(dir, file), "utf8");
      } catch {
        return "";
      }
    };
    return {
      status,
      calls: read("calls").split("\n").filter(Boolean),
      body: read("body"),
      output,
    };
  }

  const isCall = (verb: string) => (call: string) => call.startsWith(verb);

  it("opens one issue when none is open, with the labels, the run, the commit and the jobs that failed", () => {
    const result = run("none-open");
    expect(result.status).toBe(0);
    const creates = result.calls.filter(isCall("issue create"));
    expect(creates).toHaveLength(1);
    expect(creates[0]).toContain("--repo withmarfa/marfa");
    expect(creates[0]).toContain("--title Nightly failed: CI");
    expect(creates[0]).toContain("--label needs-triage");
    expect(creates[0]).toContain("--label ci");
    expect(result.calls.filter(isCall("issue comment"))).toEqual([]);
    const headings = [...result.body.matchAll(/^## (.+)$/gm)].map((m) => m[1]);
    expect(headings).toEqual([
      "Summary",
      "Context",
      "Acceptance criteria",
      "Out of scope",
      "Notes",
    ]);
    expect(result.body).toContain(
      "https://github.com/withmarfa/marfa/actions/runs/424242",
    );
    expect(result.body).toContain("0123456789abcdef0123456789abcdef01234567");
    expect(result.body).toContain("- Core checks (Linux): failed");
    expect(result.body).toContain("- Rust contract on macOS (cli): failed");
    expect(result.body).not.toContain("Classify changes");
    expect(result.body).not.toContain("Restore drill");
    expect(result.body).toContain("The nightly run passes.");
  });

  it("names a job that timed out, which GitHub ends as cancelled, beside each failed job", () => {
    const result = run("timed-out", {
      FAKE_JOBS: JSON.stringify({
        jobs: [
          {
            name: "Core / Rust, bindings, live (macOS)",
            conclusion: "cancelled",
          },
          { name: "Core checks (Linux)", conclusion: "failure" },
          { name: "Restore drill", conclusion: "skipped" },
        ],
      }),
    });
    expect(result.status).toBe(0);
    expect(result.body).toContain(
      "- Core / Rust, bindings, live (macOS): cancelled or timed out",
    );
    expect(result.body).toContain("- Core checks (Linux): failed");
    expect(result.body).not.toContain("Restore drill");
    expect(result.body).not.toContain("None ended");
  });

  it("says so when no job ended as failed or cancelled, rather than leaving the list empty", () => {
    const result = run("no-failed-job", {
      FAKE_JOBS: JSON.stringify({
        jobs: [{ name: "Image", conclusion: "success" }],
      }),
    });
    expect(result.status).toBe(0);
    expect(result.body).toContain("None ended as failed or cancelled");
  });

  it("names the workflow whose run failed", () => {
    const result = run("core", {}, { GITHUB_WORKFLOW: "Core" });
    expect(result.status).toBe(0);
    expect(result.calls.find(isCall("issue create"))).toContain(
      "--title Nightly failed: Core",
    );
  });

  it("comments on the open issue instead of opening another", () => {
    const result = run("one-open", {
      FAKE_ISSUES: JSON.stringify([
        { number: 77, title: "Nightly failed: CI" },
      ]),
    });
    expect(result.status).toBe(0);
    expect(result.calls.filter(isCall("issue create"))).toEqual([]);
    const comments = result.calls.filter(isCall("issue comment"));
    expect(comments).toHaveLength(1);
    expect(comments[0]).toContain("issue comment 77");
    expect(comments[0]).toContain("--repo withmarfa/marfa");
    expect(comments[0]).toContain(
      "https://github.com/withmarfa/marfa/actions/runs/424242",
    );
  });

  describe("with what the run found", () => {
    const FOUND =
      "- withmarfa/marfa v9.9.9: the proof was refused\n- withmarfa/plugins v9.9.8: could not be downloaded";
    const SHOWN = [
      "What the run found:",
      "",
      "    - withmarfa/marfa v9.9.9: the proof was refused",
      "    - withmarfa/plugins v9.9.8: could not be downloaded",
    ].join("\n");
    const open = {
      FAKE_ISSUES: JSON.stringify([
        { number: 77, title: "Nightly failed: CI" },
      ]),
    };

    it("says it in a new issue and in a comment, after the jobs that failed", () => {
      const env = { REPORT_DETAIL: FOUND };
      expect(run("detail-issue", {}, env).body).toContain(
        `- Rust contract on macOS (cli): failed\n\n${SHOWN}\n\n## Acceptance criteria`,
      );
      expect(run("detail-comment", open, env).calls.join("\n")).toContain(
        // `run` drops the blank lines of the calls it records.
        `- Rust contract on macOS (cli): failed\n${SHOWN.replace("\n\n", "\n")}`,
      );
    });

    it("says nothing of it when the workflow passes none", () => {
      for (const env of [{}, { REPORT_DETAIL: "" }]) {
        const { body } = run("no-detail", {}, env as Record<string, string>);
        expect(body).toContain(": failed\n\n## Acceptance criteria");
        expect(body).not.toContain("What the run found");
      }
    });

    it("keeps text from a download as plain text of a bounded length", () => {
      const hostile =
        "$(touch pwned) `id`\r\n```\n## A heading @someone \u{202e}";
      const { body, status } = run(
        "detail-hostile",
        {},
        { REPORT_DETAIL: hostile + "x".repeat(10_000) },
      );
      expect(status).toBe(0);
      const shown = body
        .split("What the run found:\n\n")[1]
        ?.split("\n\n## Acceptance criteria")[0];
      expect(shown?.split("\n").slice(0, 2)).toEqual([
        "    $(touch pwned) `id`",
        "    ```",
      ]);
      expect(shown).toMatch(/^ {4}## A heading @someone x+$/m);
      expect(shown?.length).toBeLessThan(4_100);
    });
  });

  it("asks only for an open issue with that exact title, and opens one when the search finds only others", () => {
    const result = run("similar", {
      FAKE_ISSUES: JSON.stringify([
        { number: 5, title: "Nightly failed: CI (macOS)" },
        { number: 6, title: "Why Nightly failed: CI is slow" },
        { number: 7, title: "Nightly failed: Core" },
      ]),
    });
    expect(result.status).toBe(0);
    const lists = result.calls.filter(isCall("issue list"));
    expect(lists).toHaveLength(1);
    expect(lists[0]).toContain("--state open");
    expect(lists[0]).toContain('"Nightly failed: CI" in:title');
    expect(result.calls.filter(isCall("issue create"))).toHaveLength(1);
    expect(result.calls.filter(isCall("issue comment"))).toEqual([]);
  });

  it.each([
    ["the search fails", "issue list"],
    ["the failed jobs cannot be read", "run view"],
  ])("fails loudly when %s, and opens nothing", (_, fail) => {
    const result = run(`fail-${fail.replace(" ", "-")}`, { FAKE_FAIL: fail });
    expect(result.status).not.toBe(0);
    expect(result.output).toContain("HTTP 500");
    expect(result.calls.filter(isCall("issue create"))).toEqual([]);
  });

  it("fails loudly when the issue cannot be opened", () => {
    const result = run("create-fails", { FAKE_FAIL: "issue create" });
    expect(result.status).not.toBe(0);
    expect(result.output).toContain("HTTP 500");
  });

  it("fails loudly when the comment cannot be posted", () => {
    const result = run("comment-fails", {
      FAKE_FAIL: "issue comment",
      FAKE_ISSUES: JSON.stringify([
        { number: 77, title: "Nightly failed: CI" },
      ]),
    });
    expect(result.status).not.toBe(0);
    expect(result.output).toContain("HTTP 500");
  });

  it("fails loudly when the search answers something that is not a list of issues", () => {
    const result = run("garbled", { FAKE_ISSUES: "<html>rate limited</html>" });
    expect(result.status).not.toBe(0);
    expect(result.calls.filter(isCall("issue create"))).toEqual([]);
  });

  it.each([
    "GH_TOKEN",
    "GITHUB_REPOSITORY",
    "GITHUB_WORKFLOW",
    "GITHUB_RUN_ID",
  ])(
    "fails without %s rather than reporting against the wrong place",
    (name) => {
      const result = run(`missing-${name}`, {}, { [name]: "" });
      expect(result.status).not.toBe(0);
      expect(result.calls).toEqual([]);
    },
  );
});
