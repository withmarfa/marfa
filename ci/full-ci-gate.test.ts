/**
 * `Full CI`, the check a ruleset waits on: the job of `ci.yml` that collects
 * the rest. On a draft it is named `Draft CI`, so the required `Full CI`
 * stays expected, and blocks a merge, until the run that marking the pull
 * request ready starts has finished: a skipped job passes a required check,
 * and a draft skips most jobs. On a run Dependabot starts on a pull request it
 * is named `Held CI` and skipped, for the same reason. These tests hold that it
 * exists once, under that name, waits for every other job, and passes only when
 * each job ended as success or skipped: a failed, cancelled or abandoned job
 * fails it. They also hold which jobs a held run starts.
 */
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { runInNewContext } from "node:vm";
import { parse } from "yaml";
import { describe, expect, it } from "vitest";
import {
  classify,
  forHeld,
  JOBS,
  type Job as Owed,
} from "../scripts/ci-required.js";

const ROOT = resolve(import.meta.dirname, "..");

interface Step {
  name?: string;
  if?: string;
  run?: string;
  env?: Record<string, string>;
}
interface Job {
  name?: string;
  needs?: string | string[];
  if?: string;
  "runs-on"?: string;
  permissions?: Record<string, string>;
  steps: Step[];
}

const { jobs } = parse(
  readFileSync(resolve(ROOT, ".github/workflows/ci.yml"), "utf8"),
) as { jobs: Record<string, Job> };

const GATE = "gate";
/** The job that opens an issue for a failed nightly run. Nothing waits for it. */
const REPORT = "report-failure";
const HELD =
  "github.event_name == 'pull_request' && github.actor == 'dependabot[bot]'";
const NAME = `\${{ ${HELD} && 'Held CI' || (github.event.pull_request.draft && 'Draft CI' || 'Full CI') }}`;

const needsOf = (job: Job | undefined): string[] => [job?.needs ?? []].flat();

/** What a run's conditions read. No job of it fails and nothing cancels it. */
interface Run {
  event: string;
  actor: string;
  draft: boolean;
  answers: Record<Owed, boolean>;
}

/** The value of an expression of `ci.yml`, read as JavaScript. */
function value(
  expression: string,
  run: Run,
  results: Record<string, string> = {},
): unknown {
  const source = expression
    .replace(/^\$\{\{|\}\}$/g, "")
    .replace(/contains\(needs\.\*\.result, '\w+'\)/g, "false")
    .replace(/needs\.[\w-]+\.outputs\.([\w-]+)/g, "output['$1']")
    .replace(/needs\.([\w-]+)\.result/g, "result['$1']")
    .replaceAll("github.event.pull_request.draft", "draft")
    .replaceAll("github.event_name", "event")
    .replaceAll("github.actor", "actor");
  return runInNewContext(source, {
    event: run.event,
    actor: run.actor,
    draft: run.draft,
    inputs: {},
    result: results,
    output: {
      ...Object.fromEntries(JOBS.map((job) => [job, String(run.answers[job])])),
      full: String(!run.draft && JOBS.some((job) => run.answers[job])),
    },
    cancelled: () => false,
    failure: () => false,
  });
}

/** The jobs of `ci.yml` a run starts. */
function started(run: Run): string[] {
  const results: Record<string, string> = {};
  const resultOf = (id: string): string => {
    if (results[id] !== undefined) return results[id];
    const job = jobs[id];
    const needed = needsOf(job).map(resultOf);
    // Without a status function, a job also requires that its needs passed.
    const implicit = /\b(cancelled|failure|success|always)\(\)/.test(
      job?.if ?? "",
    )
      ? true
      : needed.every((result) => result === "success");
    const starts =
      implicit && (job?.if === undefined || value(job.if, run, results));
    return (results[id] = starts ? "success" : "skipped");
  };
  return Object.keys(jobs).filter((id) => resultOf(id) === "success");
}

/** The jobs of a workflow that `Full CI` does not wait for. */
function unwaited(all: Record<string, Job>): string[] {
  const waited = new Set(needsOf(all[GATE]));
  return Object.keys(all).filter((id) => !waited.has(id));
}

describe("Full CI", () => {
  it("is one job, named Full CI, Draft CI for a draft or Held CI for a held run, and no other job has one of those names", () => {
    expect(jobs[GATE]?.name).toBe(NAME);
    expect(
      Object.entries(jobs)
        .filter(([, job]) => /Full CI|Draft CI|Held CI/.test(job.name ?? ""))
        .map(([id]) => id),
    ).toEqual([GATE]);
  });

  describe("on a run Dependabot starts on a pull request", () => {
    const held: Run = {
      event: "pull_request",
      actor: "dependabot[bot]",
      draft: false,
      answers: forHeld(),
    };
    const person: Run = { ...held, actor: "a-person", answers: classify([]) };

    it("starts only the classifier and the conformance collector", () => {
      expect(started(held)).toEqual(["changes", "conformance"]);
      expect(started({ ...held, draft: true })).toEqual([
        "changes",
        "conformance",
      ]);
      // The witness: the same evaluation starts the jobs for a person.
      expect(started(person)).toContain("quick-checks");
      expect(started(person)).toContain("rust-contract-score");
      expect(started(person)).toContain(GATE);
    });

    it("skips the gate and names it Held CI, so the required Full CI stays expected", () => {
      const gate = jobs[GATE];
      // Even with every job answered yes, as when the classifier itself failed.
      const unclassified = { ...held, answers: classify([]) };
      expect(started(unclassified)).not.toContain(GATE);
      expect(value(gate?.name ?? "", held)).toBe("Held CI");
      expect(value(gate?.name ?? "", person)).toBe("Full CI");
      expect(value(gate?.name ?? "", { ...person, draft: true })).toBe(
        "Draft CI",
      );
    });

    it("is not held on a push, in the nightly run or on a dispatch Dependabot starts", () => {
      for (const event of ["push", "schedule", "workflow_dispatch"]) {
        const run = { ...held, event, answers: classify([]) };
        expect(started(run), event).toContain(GATE);
        expect(started(run), event).toContain("quick-checks");
      }
    });
  });

  it("waits for every other job, so that adding a job without making it a need fails here", () => {
    expect(unwaited(jobs).sort()).toEqual([GATE, REPORT].sort());
    expect(needsOf(jobs[GATE]).sort()).toEqual(
      Object.keys(jobs)
        .filter((id) => id !== GATE && id !== REPORT)
        .sort(),
    );
    // The witness: the same check refuses a job nobody made a need.
    const added = {
      ...jobs,
      "a-new-job": { steps: [{ run: "true" }] },
    };
    expect(unwaited(added).sort()).toEqual([GATE, REPORT, "a-new-job"].sort());
  });

  it("is waited for by no job, so the report of a failed night cannot hold it", () => {
    for (const [id, job] of Object.entries(jobs)) {
      expect(needsOf(job), id).not.toContain(GATE);
    }
    expect(needsOf(jobs[REPORT]), REPORT).not.toContain(GATE);
  });

  it("runs after a failed job, also in a cancelled run, and is skipped when a run is cancelled with nothing failed", () => {
    // Not `always()`: a run replaced by a newer push is cancelled with every
    // job green or cancelled, and its gate must stay skipped, as a skipped job
    // never reports as `Full CI`. A run the fail-fast jobs cancelled has a
    // failed job, and its gate must still run to fail, or `Full CI` would
    // stay expected.
    expect(jobs[GATE]?.if).toBe(
      `\${{ !(${HELD}) && (!cancelled() || contains(needs.*.result, 'failure')) }}`,
    );
    expect(jobs[GATE]?.["runs-on"]).toBe("ubuntu-latest");
  });

  describe("when a quick job fails on a pull request", () => {
    const quick = [
      ["stop-after-format", "quick-checks"],
      ["stop-after-typecheck", "typecheck"],
      ["stop-after-lint", "lint"],
    ] as const;

    it.each(quick)(
      "%s cancels the run once %s has failed, and only then",
      (id, after) => {
        const job = jobs[id];
        expect(needsOf(job)).toEqual(["changes", after]);
        // Never on `main`, a nightly or a dispatch, and never for a draft,
        // which runs no slow job.
        expect(job?.if).toBe(
          "${{ failure() && needs.changes.result == 'success' && github.event_name == 'pull_request' && !github.event.pull_request.draft }}",
        );
        expect(job?.permissions).toEqual({ actions: "write" });
        expect(job?.steps).toHaveLength(1);
        expect(job?.steps[0]?.run).toContain('gh run cancel "$GITHUB_RUN_ID"');
      },
    );

    it("leaves the gate waiting for the stopping jobs, so a run that stopped reports `Full CI` red", () => {
      for (const [id, after] of quick) {
        expect(needsOf(jobs[GATE])).toContain(id);
        expect(needsOf(jobs[GATE])).toContain(after);
      }
    });

    it("is read by the shell step as failed, whatever else was cancelled", () => {
      const script = jobs[GATE]?.steps[0]?.run ?? "exit 99";
      const results = "failure cancelled cancelled skipped cancelled";
      expect(() =>
        execFileSync("bash", ["-e", "-c", script], {
          env: { ...process.env, RESULTS: results },
          stdio: "pipe",
        }),
      ).toThrow();
    });
  });

  it("reads the results of the jobs it waits for, and does nothing else", () => {
    expect(jobs[GATE]?.steps.map((step) => step.env)).toEqual([
      { RESULTS: "${{ join(needs.*.result, ' ') }}" },
    ]);
    expect(jobs[GATE]?.steps).toHaveLength(1);
  });

  describe("as the shell step reads the results", () => {
    const script = jobs[GATE]?.steps[0]?.run ?? "exit 99";
    const status = (results: string): number => {
      try {
        execFileSync("bash", ["-e", "-c", script], {
          env: { ...process.env, RESULTS: results },
          stdio: "pipe",
        });
        return 0;
      } catch (error) {
        return (error as { status: number }).status;
      }
    };

    it.each([
      ["every job passed", "success success success success"],
      ["the classifier skipped jobs", "success skipped skipped skipped"],
      ["every job was skipped", "skipped skipped skipped"],
      ["a lone job passed", "success"],
    ])("passes when %s", (_, results) => {
      expect(status(results)).toBe(0);
    });

    it.each([
      ["a job failed", "success failure skipped success"],
      ["the first job failed", "failure skipped skipped"],
      ["the last job failed", "success success failure"],
      ["a job was cancelled", "success success cancelled"],
      ["a lone job failed", "failure"],
      ["a lone job was cancelled", "cancelled"],
      ["a failure is among skipped jobs", "skipped failure skipped"],
      ["a job was abandoned", "success abandoned success"],
      ["the first job was abandoned", "abandoned skipped skipped"],
      ["the last job was abandoned", "success success abandoned"],
      ["a lone job was abandoned", "abandoned"],
      ["a job ended in a result no one has named", "success timed_out success"],
    ])("fails when %s", (_, results) => {
      expect(status(results)).toBe(1);
    });
  });
});
