import { execFileSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { afterAll, describe, expect, it } from "vitest";
import { NIGHTLY_RUN_NAME } from "../scripts/ci-required.js";

const ROOT = resolve(import.meta.dirname, "..");
const SCRIPT = join(ROOT, "scripts", "nightly-covered.sh");
const NIGHTLY_FILES = ["ci.yml", "core.yml", "benchmarks.yml"];

interface Job {
  name?: string;
  needs?: string | string[];
  if?: string;
  "runs-on"?: string;
  permissions?: Record<string, string>;
  steps?: { id?: string; run?: string; env?: Record<string, string> }[];
}
interface Workflow {
  on: {
    schedule: { cron: string }[];
    workflow_dispatch: {
      inputs: Record<string, { type: string; default: boolean }>;
    };
  };
  "run-name"?: string;
  concurrency?: { group: string; "cancel-in-progress": boolean | string };
  jobs: Record<string, Job>;
}

const workflow = (file: string) =>
  parse(
    readFileSync(join(ROOT, ".github", "workflows", file), "utf8"),
  ) as Workflow;

describe("the nightly started by a dispatch", () => {
  it.each(NIGHTLY_FILES)(
    "%s takes a boolean `nightly` input, names that run, and keeps its schedule late as the fallback",
    (file) => {
      const { on, "run-name": runName } = workflow(file);
      expect(on.workflow_dispatch.inputs.nightly).toMatchObject({
        type: "boolean",
        default: false,
      });
      expect(runName).toBe(
        `\${{ inputs.nightly && '${NIGHTLY_RUN_NAME}' || '' }}`,
      );
      expect(on.schedule).toHaveLength(1);
      const [minute, hour] = (on.schedule[0]?.cron ?? "").split(" ");
      expect(Number(hour)).toBe(20);
      expect(["0", "30"]).not.toContain(minute);
    },
  );

  it("names the run the same in the script, the release gate and the classifier", () => {
    expect(readFileSync(SCRIPT, "utf8")).toContain(
      `run_name="${NIGHTLY_RUN_NAME}"`,
    );
    expect(
      readFileSync(join(ROOT, ".github/workflows/release.yml"), "utf8"),
    ).toContain(`.display_title != "${NIGHTLY_RUN_NAME}"`);
  });

  it.each(["core.yml", "benchmarks.yml"])(
    "%s checks first, on a schedule only, with the one permission it needs, and its work waits for that check",
    (file) => {
      const { jobs } = workflow(file);
      const check = jobs["nightly-check"];
      expect(Object.keys(jobs)[0]).toBe("nightly-check");
      expect(check?.if).toBe("${{ github.event_name == 'schedule' }}");
      expect(check?.["runs-on"]).toBe("ubuntu-latest");
      expect(check?.permissions).toEqual({ contents: "read", actions: "read" });
      expect(check?.steps?.at(-1)).toMatchObject({
        id: "covered",
        run: "scripts/nightly-covered.sh",
        env: { GH_TOKEN: "${{ github.token }}" },
      });
      const first = file === "core.yml" ? "core" : "server";
      expect(jobs[first]?.needs).toBe("nightly-check");
      expect(jobs[first]?.if).toBe(
        "${{ !cancelled() && needs.nightly-check.outputs.covered != 'true' }}",
      );
    },
  );

  it("ci.yml asks in the job that classifies, so a covered night leaves every job skipped and the gate green", () => {
    const { jobs } = workflow("ci.yml");
    const steps = jobs.changes?.steps ?? [];
    const covered = steps.findIndex((step) => step.id === "covered");
    expect(covered).toBeGreaterThan(-1);
    expect(covered).toBeLessThan(
      steps.findIndex((step) => step.id === "classify"),
    );
    expect(steps[covered]?.run).toBe("scripts/nightly-covered.sh");
    expect(jobs.changes?.["runs-on"]).toBe("ubuntu-latest");
  });

  it.each(["ci.yml", "core.yml"])(
    "%s keeps a group per run for everything but a push, so a push to main neither cancels a nightly dispatch nor waits for it",
    (file) => {
      const concurrency = workflow(file).concurrency;
      expect(concurrency?.group).toMatch(
        /github\.event_name == 'push' && github\.ref\)? \|\| github\.run_id \}\}$/,
      );
      expect([false, "${{ github.event_name == 'pull_request' }}"]).toContain(
        concurrency?.["cancel-in-progress"],
      );
    },
  );
});

describe("scripts/nightly-covered.sh", () => {
  const scratch = mkdtempSync(join(tmpdir(), "nightly-covered-"));
  afterAll(() => {
    rmSync(scratch, { recursive: true, force: true });
  });

  const hoursAgo = (hours: number) =>
    new Date(Date.now() - hours * 3_600_000)
      .toISOString()
      .replace(/\.\d+Z$/, "Z");

  const dispatched = (hours: number, extra: Record<string, unknown> = {}) => ({
    event: "workflow_dispatch",
    head_branch: "main",
    display_title: NIGHTLY_RUN_NAME,
    conclusion: "success",
    created_at: hoursAgo(hours),
    html_url: "https://github.com/example/marfa/actions/runs/1",
    ...extra,
  });

  let count = 0;
  function ask(
    answer: string | null,
    env: Record<string, string | undefined> = {},
  ): { covered: string; calls: string[] } {
    const dir = join(scratch, String((count += 1)));
    mkdirSync(join(dir, "bin"), { recursive: true });
    const gh = join(dir, "bin", "gh");
    writeFileSync(
      gh,
      [
        "#!/bin/bash",
        'echo "$*" >> "$FAKE_DIR/calls"',
        'if [ "$FAKE_ANSWER" = FAIL ]; then echo "gh: HTTP 500" >&2; exit 1; fi',
        'printf "%s" "$FAKE_ANSWER"',
        "",
      ].join("\n"),
    );
    chmodSync(gh, 0o755);
    const output = join(dir, "output");
    writeFileSync(output, "");
    try {
      execFileSync("bash", [SCRIPT], {
        env: {
          PATH: `${join(dir, "bin")}:${process.env.PATH ?? ""}`,
          FAKE_DIR: dir,
          FAKE_ANSWER: answer ?? "FAIL",
          GITHUB_OUTPUT: output,
          GITHUB_EVENT_NAME: "schedule",
          GITHUB_REPOSITORY: "example/marfa",
          GITHUB_WORKFLOW_REF:
            "example/marfa/.github/workflows/ci.yml@refs/heads/main",
          ...env,
        },
        encoding: "utf8",
        stdio: "pipe",
      });
    } catch {
      // A failed run leaves `covered` unwritten, which the tests read.
    }
    const read = (file: string) => {
      try {
        return readFileSync(join(dir, file), "utf8");
      } catch {
        return "";
      }
    };
    return {
      covered: read("output").trim(),
      calls: read("calls").split("\n").filter(Boolean),
    };
  }

  const runs = (...list: unknown[]) => JSON.stringify({ workflow_runs: list });

  it("is covered by a nightly dispatch of this workflow on main in the last 30 hours, whatever the workflow's file", () => {
    const result = ask(runs(dispatched(25)));
    expect(result.covered).toBe("covered=true");
    expect(result.calls).toEqual([
      "api repos/example/marfa/actions/workflows/ci.yml/runs?event=workflow_dispatch&branch=main&per_page=50",
    ]);
    const core = ask(runs(dispatched(2)), {
      GITHUB_WORKFLOW_REF:
        "example/marfa/.github/workflows/core.yml@refs/heads/main",
    });
    expect(core.covered).toBe("covered=true");
    expect(core.calls[0]).toContain("workflows/core.yml/runs");
  });

  it.each<[string, unknown]>([
    ["one older than 30 hours", dispatched(31)],
    [
      "a dispatch that is not the nightly",
      dispatched(3, { display_title: "CI" }),
    ],
    ["a dispatch of another branch", dispatched(3, { head_branch: "next" })],
    ["one that was cancelled", dispatched(3, { conclusion: "cancelled" })],
    ["one that was skipped", dispatched(3, { conclusion: "skipped" })],
    [
      "one that never started",
      dispatched(3, { conclusion: "startup_failure" }),
    ],
  ])("is not covered by %s", (_, run) => {
    expect(ask(runs(run)).covered).toBe("covered=false");
  });

  it("counts a nightly dispatch still running or one that failed, which reported itself", () => {
    expect(ask(runs(dispatched(1, { conclusion: null }))).covered).toBe(
      "covered=true",
    );
    expect(ask(runs(dispatched(1, { conclusion: "failure" }))).covered).toBe(
      "covered=true",
    );
    expect(ask(runs(dispatched(1, { conclusion: "timed_out" }))).covered).toBe(
      "covered=true",
    );
  });

  it("finds a nightly dispatch among other runs", () => {
    expect(
      ask(
        runs(
          dispatched(30),
          dispatched(3, { display_title: "CI" }),
          dispatched(5),
        ),
      ).covered,
    ).toBe("covered=true");
    expect(ask(runs()).covered).toBe("covered=false");
  });

  it.each<[string, string | null, Record<string, string>]>([
    ["the runs cannot be read", null, {}],
    ["the answer is not JSON", "<html>rate limited</html>", {}],
    ["the answer holds no runs", "{}", {}],
    [
      "the workflow is unknown",
      runs(dispatched(1)),
      { GITHUB_WORKFLOW_REF: "" },
    ],
    [
      "the repository is unknown",
      runs(dispatched(1)),
      { GITHUB_REPOSITORY: "" },
    ],
  ])(
    "does the night when %s, because twice is better than never",
    (_, answer, env) => {
      expect(ask(answer, env).covered).toBe("covered=false");
    },
  );

  it.each(["push", "pull_request", "workflow_dispatch"])(
    "never asks and never covers a %s",
    (event) => {
      const result = ask(runs(dispatched(1)), { GITHUB_EVENT_NAME: event });
      expect(result.covered).toBe("covered=false");
      expect(result.calls).toEqual([]);
    },
  );
});
