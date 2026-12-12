import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import { parse } from "yaml";
import { describe, expect, it } from "vitest";

const WORKFLOWS = resolve(import.meta.dirname, "..", ".github", "workflows");
const CALLED = "./.github/workflows/core-live.yml";

interface Step {
  name?: string;
  if?: string;
  run?: string;
}
interface Job {
  name?: string;
  uses?: string;
  needs?: string | string[];
  if?: string;
  outputs?: Record<string, string>;
  "runs-on"?: string;
  permissions?: Record<string, string>;
  steps?: Step[];
}
interface Workflow {
  on: string | string[] | Record<string, unknown>;
  concurrency?: unknown;
  permissions?: Record<string, string>;
  jobs: Record<string, Job>;
}

const read = (file: string): string =>
  readFileSync(resolve(WORKFLOWS, file), "utf8");
const workflow = (file: string): Workflow => parse(read(file)) as Workflow;
const needsOf = (job: Job | undefined): string[] => [job?.needs ?? []].flat();

const files = readdirSync(WORKFLOWS).filter((file) => /\.ya?ml$/.test(file));

const ON_PULL_REQUEST = ["ci.yml", "codeql.yml", "pr-description.yml"];

const PULL_REQUEST_EVENTS = ["pull_request", "pull_request_target"];

const eventsOf = (on: Workflow["on"]): string[] =>
  typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on);

const startsOnPullRequest = (all: Record<string, Workflow>): string[] =>
  Object.entries(all)
    .filter(([, { on }]) =>
      eventsOf(on).some((event) => PULL_REQUEST_EVENTS.includes(event)),
    )
    .map(([file]) => file)
    .sort();

describe("the core's live checks under Full CI", () => {
  const all = Object.fromEntries(files.map((file) => [file, workflow(file)]));

  it("start on a pull request only as a job of ci.yml, so that no other workflow runs them beside the gate", () => {
    expect(startsOnPullRequest(all)).toEqual(ON_PULL_REQUEST);
    expect(
      startsOnPullRequest({
        ...all,
        "core.yml": { ...all["core.yml"]!, on: { pull_request: null } },
      }),
    ).toContain("core.yml");
    for (const on of [
      "pull_request",
      "pull_request_target",
      ["push", "pull_request"],
      ["push", "pull_request_target"],
      { pull_request_target: null },
    ]) {
      expect(
        startsOnPullRequest({
          ...all,
          "core.yml": { ...all["core.yml"]!, on },
        }),
        JSON.stringify(on),
      ).toContain("core.yml");
    }
    expect(
      startsOnPullRequest({
        ...all,
        "core.yml": { ...all["core.yml"]!, on: ["push", "schedule"] },
      }),
    ).not.toContain("core.yml");
  });

  it("are the core job of ci.yml, which calls the workflow and nothing else of it", () => {
    const { jobs } = workflow("ci.yml");
    expect(jobs.core).toEqual({
      name: "Core",
      needs: "changes",
      if: "${{ !cancelled() && github.event_name == 'pull_request' && (needs.changes.result != 'success' || needs.changes.outputs.core != 'false') }}",
      uses: CALLED,
      with: {
        "swift-built":
          "${{ needs.changes.outputs.core-checks != 'false' && needs.changes.outputs.swift-package != 'false' }}",
        macos: "${{ needs.changes.outputs.core-macos != 'false' }}",
      },
    });
    expect(jobs.changes?.outputs?.core).toBe(
      "${{ steps.classify.outputs.core }}",
    );
    expect(jobs.changes?.outputs?.["core-macos"]).toBe(
      "${{ steps.classify.outputs.core-macos }}",
    );
  });

  it("are waited for by Full CI and by the report of a failed night", () => {
    const { jobs } = workflow("ci.yml");
    expect(needsOf(jobs.gate)).toContain("core");
    expect(needsOf(jobs["report-failure"])).toContain("core");
  });

  it("run for a push to main, the nightly and a dispatch from core.yml, which calls the same workflow", () => {
    const { on, jobs, concurrency } = workflow("core.yml");
    expect(Object.keys(on).sort()).toEqual([
      "push",
      "schedule",
      "workflow_dispatch",
    ]);
    expect(jobs.core).toEqual({
      name: "Core",
      needs: "nightly-check",
      if: "${{ !cancelled() && needs.nightly-check.outputs.covered != 'true' }}",
      uses: CALLED,
    });
    expect(Object.keys(jobs)).toEqual([
      "nightly-check",
      "core",
      "report-failure",
    ]);
    expect(needsOf(jobs["report-failure"])).toEqual(["nightly-check", "core"]);
    expect(concurrency).toEqual({
      group:
        "${{ github.workflow }}-${{ github.event_name == 'push' && github.ref || github.run_id }}",
      "cancel-in-progress": false,
    });
  });

  it("are one workflow that only another can call, with nothing a caller's run could collide with", () => {
    const text = read("core-live.yml");
    const { on, jobs, concurrency, permissions } = workflow("core-live.yml");
    // `github.workflow` in a called workflow is the caller's, so a group here would cancel the caller.
    expect(on).toEqual({
      workflow_call: {
        inputs: {
          "swift-built": {
            description:
              "The caller already built the Swift package with build.sh",
            type: "boolean",
            default: false,
          },
          macos: {
            description:
              "Also run the part that needs a Mac, the folder watch and the Swift package",
            type: "boolean",
            default: true,
          },
        },
      },
    });
    expect(concurrency).toBeUndefined();
    expect(permissions).toEqual({ contents: "read" });
    expect(Object.keys(jobs)).toEqual(["live-linux", "live-macos"]);
    expect(jobs["live-linux"]?.name).toBe("Rust, bindings, live (Linux)");
    expect(jobs["live-linux"]?.["runs-on"]).toBe("ubuntu-latest");
    expect(jobs["live-linux"]?.if).toBeUndefined();
    expect(jobs["live-macos"]?.name).toBe("Rust, bindings, live (macOS)");
    expect(jobs["live-macos"]?.["runs-on"]).toBe("macos-26");
    expect(jobs["live-macos"]?.if).toBe("${{ inputs.macos }}");
    for (const job of Object.values(jobs)) {
      expect(job.permissions).toBeUndefined();
      expect(job.needs).toBeUndefined();
    }
    expect(text).not.toMatch(/\$\{\{\s*secrets\./);
  });

  it("run the live tests and the Node module on Linux, and only the folder watch and the Swift package on a Mac", () => {
    const { jobs } = workflow("core-live.yml");
    const runs = (id: string): string =>
      (jobs[id]?.steps ?? []).map((step) => step.run ?? "").join("\n");
    const linux = runs("live-linux");
    const mac = runs("live-macos");
    expect(linux).toContain(
      "cargo nextest run --locked --workspace --run-ignored only",
    );
    expect(linux).toContain("pnpm --ignore-workspace run build");
    expect(linux).toContain("pnpm --ignore-workspace run test");
    expect(linux).toContain("scripts/binding-proof.sh");
    expect(linux).not.toContain("build.sh\n");
    expect(mac).toContain(
      "cargo nextest run --locked -p marfa-core --test live_folders --run-ignored only",
    );
    expect(mac).toContain("./build.sh");
    expect(mac).not.toMatch(/pnpm|binding-proof|--workspace/);
    for (const text of [linux, mac]) {
      expect(text).toContain("cargo build --locked --release -p marfa-server");
      expect(text).toContain("scripts/server-up.sh");
    }
  });
});
