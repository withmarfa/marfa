import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { describe, expect, it } from "vitest";

const WORKFLOWS = resolve(import.meta.dirname, "..", ".github", "workflows");

interface Step {
  name?: string;
  "timeout-minutes"?: number;
  if?: string;
  uses?: string;
}
interface Job {
  "timeout-minutes"?: number;
  uses?: string;
  steps?: Step[];
}

const LIMITS: Record<string, number> = {
  "ci.yml:changes": 3,
  "ci.yml:quick-checks": 5,
  "ci.yml:typecheck": 5,
  "ci.yml:lint": 5,
  "ci.yml:stop-after-format": 3,
  "ci.yml:stop-after-typecheck": 3,
  "ci.yml:stop-after-lint": 3,
  "ci.yml:workspace-tests": 5,
  "ci.yml:core-checks": 60,
  "ci.yml:core-checks-linux": 40,
  "ci.yml:core-deny": 10,
  "ci.yml:core-fault-injection": 10,
  "ci.yml:core-native": 50,
  "ci.yml:core-fuzz": 50,
  "ci.yml:conformance-offline": 10,
  "ci.yml:mcp-conformance": 5,
  "ci.yml:conformance": 3,
  "ci.yml:rust-contract": 45,
  "ci.yml:rust-contract-release": 45,
  "ci.yml:rust-contract-shards": 25,
  "ci.yml:rust-contract-release-check": 10,
  "ci.yml:rust-contract-score": 10,
  "ci.yml:restore-drill": 30,
  "ci.yml:rust-contract-macos": 40,
  "ci.yml:rust-contract-macos-shards": 50,
  "ci.yml:rust-contract-macos-score": 5,
  "ci.yml:image": 60,
  "ci.yml:types-freshness": 15,
  "ci.yml:version-fields": 5,
  "ci.yml:clients-freshness": 15,
  "ci.yml:gate": 3,
  "ci.yml:report-failure": 5,
  "core-live.yml:live": 75,
  "core.yml:report-failure": 5,
  "codeql.yml:analyze": 30,
  "benchmarks.yml:server": 30,
  "benchmarks.yml:benchmarks": 105,
  "benchmarks.yml:scale": 180,
  "benchmarks.yml:report-failure": 5,
  "cloudflared-upkeep.yml:check": 5,
  "cloudflared-upkeep.yml:report-failure": 5,
  "cache-upkeep.yml:prune": 5,
  "cache-upkeep.yml:report-failure": 5,
  "pdfium-upkeep.yml:prepare": 10,
  "pdfium-upkeep.yml:report-failure": 5,
  "pr-description.yml:description": 5,
  "release.yml:require-green-ci": 5,
  "release.yml:require-green-core": 5,
  "release.yml:version": 5,
  "release.yml:programs-macos": 90,
  "release.yml:sign": 105,
  "release.yml:programs-linux": 70,
  "release.yml:run-linux": 5,
  "release.yml:collect": 5,
  "release.yml:image": 15,
  "release.yml:install-proof": 10,
  "release.yml:publish": 15,
  "release.yml:tap": 5,
};

const workflows = readdirSync(WORKFLOWS).filter((file) =>
  file.endsWith(".yml"),
);
const files = workflows.filter((file) => file !== "release.yml");

const jobsOf = (file: string): [string, Job][] =>
  Object.entries(
    (
      parse(readFileSync(join(WORKFLOWS, file), "utf8")) as {
        jobs: Record<string, Job>;
      }
    ).jobs,
  );

const KEPT_ON_SUCCESS = new Set([
  "ci.yml:rust-contract:Keep the server",
  "ci.yml:rust-contract-release:Keep the server without test hooks",
  "ci.yml:rust-contract-shards:Keep the report",
  "ci.yml:rust-contract-release-check:Keep the report",
  "ci.yml:rust-contract-macos:Keep what is under test",
  "ci.yml:rust-contract-macos-shards:Keep the report",
  "ci.yml:rust-contract-shards:Keep the server log",
  "ci.yml:rust-contract-release-check:Keep the server log",
  "benchmarks.yml:server:Keep the server",
  "benchmarks.yml:benchmarks:Keep the load reports",
  "benchmarks.yml:scale:Keep the scale figures",
]);

describe("job limits", () => {
  it.each(workflows)(
    "%s gives every job that runs steps the time limit LIMITS names",
    (file) => {
      for (const [id, job] of jobsOf(file)) {
        // GitHub refuses `timeout-minutes` on a job that calls a workflow.
        if (job.uses !== undefined) continue;
        expect(job["timeout-minutes"], `${file}: ${id}`).toBe(
          LIMITS[`${file}:${id}`],
        );
      }
    },
  );

  it("names only jobs that exist", () => {
    const found = new Set(
      workflows.flatMap((file) =>
        jobsOf(file)
          .filter(([, job]) => job.uses === undefined)
          .map(([id]) => `${file}:${id}`),
      ),
    );
    for (const key of Object.keys(LIMITS))
      expect(found.has(key), key).toBe(true);
  });

  it("gives each step of the scale benchmark a limit, the sum of which leaves the job's room to finish", () => {
    const job = jobsOf("benchmarks.yml").find(([id]) => id === "scale")?.[1];
    expect(job).toBeDefined();
    const steps = job?.steps ?? [];
    const heavy = steps.filter(
      (step) =>
        step["timeout-minutes"] !== undefined ||
        /^(Build|Boot|Seed|Restart|Reads|Parent|Archive|Storage|Device|Folder)/.test(
          step.name ?? "",
        ),
    );
    expect(heavy.length).toBeGreaterThan(8);
    for (const step of heavy) {
      expect(step["timeout-minutes"], step.name).toBeTypeOf("number");
    }
    const sum = heavy.reduce(
      (a, step) => a + (step["timeout-minutes"] ?? 0),
      0,
    );
    const reserve = 20;
    expect(sum + reserve).toBeLessThanOrEqual(job?.["timeout-minutes"] ?? 0);
  });

  it.each(files)("%s uploads an artifact only after a failure", (file) => {
    for (const [id, job] of jobsOf(file)) {
      for (const step of job.steps ?? []) {
        if (!step.uses?.startsWith("actions/upload-artifact")) continue;
        const key = `${file}:${id}:${step.name ?? ""}`;
        if (KEPT_ON_SUCCESS.has(key)) continue;
        expect(step.if, key).toBe("failure()");
      }
    }
  });

  it("names only artifact steps that exist", () => {
    const found = new Set(
      files.flatMap((file) =>
        jobsOf(file).flatMap(([id, job]) =>
          (job.steps ?? [])
            .filter((step) => step.uses?.startsWith("actions/upload-artifact"))
            .map((step) => `${file}:${id}:${step.name ?? ""}`),
        ),
      ),
    );
    for (const key of KEPT_ON_SUCCESS) expect(found.has(key), key).toBe(true);
  });
});
