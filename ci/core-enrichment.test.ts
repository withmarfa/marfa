/**
 * The two jobs that prove `marfa-enrichment`: the native build on x86_64 Linux
 * and the fault-injection tests. A reader that is confined by Landlock and
 * seccomp can only be shown confined on the kernel and the CPU it ships for,
 * and a green run that never built the native readers, never counted a read's
 * sandbox or never fuzzed would vouch for nothing. The fuzz is a job of its
 * own that only the nightly runs.
 *
 * The workflow is parsed, not grepped, so a step that only mentions a command
 * in a comment does not count.
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { parse } from "yaml";
import { describe, expect, it } from "vitest";
import {
  classify,
  forNightly,
  JOBS,
  NIGHTLY_JOBS,
} from "../scripts/ci-required.js";

const ROOT = resolve(import.meta.dirname, "..");

interface Step {
  name?: string;
  if?: string;
  run?: string;
  uses?: string;
  id?: string;
  with?: Record<string, string>;
  "working-directory"?: string;
}
interface Job {
  name?: string;
  if?: string;
  needs?: string | string[];
  "runs-on"?: string;
  "timeout-minutes"?: number;
  env?: Record<string, string>;
  steps: Step[];
}

const { jobs } = parse(
  readFileSync(resolve(ROOT, ".github/workflows/ci.yml"), "utf8"),
) as { jobs: Record<string, Job> };

const native = jobs["core-native"];
const fuzz = jobs["core-fuzz"];
const faults = jobs["core-fault-injection"];
const macos = jobs["core-checks"];
const NATIVE_DIR = "core/marfa-enrichment/native";

const runs = (job: Job | undefined): string =>
  (job?.steps ?? []).map((step) => step.run ?? "").join("\n");

describe("the native build", () => {
  it("exists, on a standard x86_64 Ubuntu runner", () => {
    expect(native?.name).toBe("Core native (x86_64 Linux)");
    expect(native?.["runs-on"]).toBe("ubuntu-latest");
  });

  it("builds x86_64 musl from pinned sources and runs the whole matrix, and does not fuzz", () => {
    const text = runs(native);
    expect(text).toContain(`${NATIVE_DIR}/release.sh "$TARGET" --full`);
    expect(text).not.toContain("fuzz.sh");
    expect(text).not.toContain("fuzz/");
    expect(JSON.stringify(native)).not.toContain("fuzz");
    // The witness: the target is the one a Linux kernel without emulation
    // can hold to `Full`.
    expect(native?.env?.TARGET).toBe("x86_64-unknown-linux-musl");
  });

  it("counts the cases that passed, and fails for too few", () => {
    const step = native?.steps.find((s) => s.name?.includes("matrix ran"));
    expect(step?.run).toContain("^PASS ");
    expect(step?.run).toMatch(/-lt \d+/);
    expect(step?.run).toContain("exit 1");
  });

  it("restores a cache keyed on the pins, the patches and the build scripts, and saves only from main", () => {
    const key = native?.steps.find((s) => s.id === "key")?.run ?? "";
    for (const file of [
      "manifest.txt",
      "patches/**",
      "build.sh",
      "pdfium.sh",
      "tesseract.sh",
      "models.sh",
      "lib.sh",
      "linux/**",
    ]) {
      expect(key, file).toContain(`${NATIVE_DIR}/${file}`);
    }
    const restore = native?.steps.find((s) =>
      s.uses?.startsWith("actions/cache/restore"),
    );
    const save = native?.steps.find((s) =>
      s.uses?.startsWith("actions/cache/save"),
    );
    expect(restore?.with?.key).toBe("${{ steps.key.outputs.key }}");
    expect(save?.with?.key).toBe("${{ steps.key.outputs.key }}");
    expect(save?.if).toContain("github.ref == 'refs/heads/main'");
    expect(restore?.if).toBeUndefined();
    // What is cached is what the manifest pins: downloads and PDFium's library.
    for (const step of [restore, save]) {
      expect(step?.with?.path).toContain("marfa-native/downloads");
      expect(step?.with?.path).toContain("marfa-native/archives");
    }
  });

  it("says plainly what failed and keeps the report only after a failure", () => {
    const say = native?.steps.find((s) => s.name === "Say what failed");
    expect(say?.if).toBe("${{ failure() }}");
    expect(say?.run).toContain("GITHUB_STEP_SUMMARY");
    expect(say?.run).toContain("::error::");
    const keep = native?.steps.find((s) =>
      s.uses?.startsWith("actions/upload-artifact"),
    );
    expect(keep?.if).toBe("failure()");
  });

  it("leaves NOTICES.txt as the build makes it, and checks that it exists", () => {
    const text = runs(native);
    expect(text).toContain("NOTICES.txt");
    // The witness: the patterns recognize a step that writes to it.
    const writes =
      /(>>?\s*"?[^\s"]*NOTICES\.txt|\b(sed|tee|rm)\b[^\n]*NOTICES\.txt)/;
    expect('echo x >> "$out/NOTICES.txt"').toMatch(writes);
    expect("sed -i s/a/b/ NOTICES.txt").toMatch(writes);
    // Nothing in the workflow writes to it.
    expect(text).not.toMatch(writes);
  });
});

describe("the fuzz job", () => {
  it("builds the programs and the test files the fuzz reads, then fuzzes with a fixed seed", () => {
    expect(fuzz?.name).toBe("Core native fuzz (x86_64 Linux)");
    expect(fuzz?.["runs-on"]).toBe("ubuntu-latest");
    expect(fuzz?.env?.TARGET).toBe("x86_64-unknown-linux-musl");
    const names = fuzz?.steps.map((s) => s.name) ?? [];
    const build = names.indexOf("Build and check the programs");
    const fuzzing = names.indexOf("Fuzz the reader");
    expect(build).toBeGreaterThan(-1);
    expect(fuzzing).toBeGreaterThan(build);
    expect(fuzz?.steps[build]?.run).toContain(
      `${NATIVE_DIR}/release.sh "$TARGET" --full`,
    );
    expect(fuzz?.steps[fuzzing]?.run).toBe(
      `${NATIVE_DIR}/fuzz.sh "$TARGET" 300 --jobs 2 --seed 1`,
    );
  });

  it("runs only on the schedule: no push, pull request or dispatch, and no input", () => {
    expect(fuzz?.if).toBe("${{ github.event_name == 'schedule' }}");
    expect(JOBS).not.toContain("core-fuzz");
    expect(NIGHTLY_JOBS).not.toContain("core-fuzz");
    const workflow = parse(
      readFileSync(resolve(ROOT, ".github/workflows/ci.yml"), "utf8"),
    ) as { on: { workflow_dispatch: { inputs: Record<string, unknown> } } };
    expect(Object.keys(workflow.on.workflow_dispatch.inputs)).toEqual([
      "macos",
    ]);
    // The witness: the other scheduled-only jobs state the event the same way.
    expect(jobs["rust-contract-macos"]?.if).toContain(
      "github.event_name == 'schedule'",
    );
    // No other job runs the fuzz.
    for (const [name, job] of Object.entries(jobs))
      if (name !== "core-fuzz")
        expect(runs(job), name).not.toContain("fuzz.sh");
  });

  it("restores the cache the native job saves and never saves it", () => {
    const key = (job: Job | undefined) =>
      job?.steps.find((s) => s.id === "key")?.run;
    expect(key(fuzz)).toBeDefined();
    expect(key(fuzz)).toBe(key(native));
    expect(
      fuzz?.steps.some((s) => s.uses?.startsWith("actions/cache/save")),
    ).toBe(false);
    expect(
      fuzz?.steps.find((s) => s.uses?.startsWith("actions/cache/restore"))?.with
        ?.key,
    ).toBe("${{ steps.key.outputs.key }}");
  });

  it("shows the fuzz log's last lines and keeps the findings only after a failure", () => {
    const say = fuzz?.steps.find((s) => s.name === "Say what failed");
    expect(say?.if).toBe("${{ failure() }}");
    expect(say?.run).toContain("fuzz/run.log");
    expect(say?.run).toContain("GITHUB_STEP_SUMMARY");
    const keep = fuzz?.steps.find((s) =>
      s.uses?.startsWith("actions/upload-artifact"),
    );
    expect(keep?.if).toBe("failure()");
    expect(keep?.with?.path).toContain("fuzz/findings/");
  });
});

describe("the fault-injection job", () => {
  it("runs the crate's lints and tests with the feature, on Linux, under nextest", () => {
    expect(faults?.name).toBe("Core fault injection (Linux)");
    expect(faults?.["runs-on"]).toBe("ubuntu-latest");
    const text = runs(faults);
    expect(text).toContain(
      "cargo clippy --locked -p marfa-enrichment --all-targets --features fault-injection",
    );
    expect(text).toContain(
      "cargo nextest run --locked -p marfa-enrichment --features fault-injection",
    );
  });

  it("is run on macOS as well, where the sandbox and the memory watch are other code", () => {
    const text = runs(macos);
    expect(text).toContain(
      "cargo nextest run --locked -p marfa-enrichment --features fault-injection",
    );
    expect(text).toContain(
      "cargo clippy --locked -p marfa-enrichment --all-targets --features fault-injection",
    );
    // The first run's report is read before the second writes over it.
    const first = text.indexOf("cargo nextest run --locked --workspace");
    const report = text.indexOf("scripts/report-flaky.py", first);
    const second = text.indexOf("--features fault-injection", report);
    expect(first).toBeGreaterThan(-1);
    expect(report).toBeGreaterThan(first);
    expect(second).toBeGreaterThan(report);
  });
});

describe("the gate and the nightly", () => {
  it.each(["gate", "report-failure"])("%s waits for the three jobs", (name) => {
    const needs = [jobs[name]?.needs ?? []].flat();
    expect(needs).toContain("core-native");
    expect(needs).toContain("core-fault-injection");
    expect(needs).toContain("core-fuzz");
  });

  it("runs both for a push to main and a dispatch, which name no path", () => {
    const all = classify([]);
    expect(all["core-native"]).toBe(true);
    expect(all["core-fault-injection"]).toBe(true);
  });

  it("leaves both to the push to main: the nightly runs only what needs a Mac", () => {
    expect(NIGHTLY_JOBS).not.toContain("core-native");
    expect(NIGHTLY_JOBS).not.toContain("core-fault-injection");
    const night = forNightly();
    expect(night["core-native"]).toBe(false);
    expect(night["core-fault-injection"]).toBe(false);
    // The witness: the nightly does run `Core checks`, which holds the
    // fault-injection tests on macOS.
    expect(night["core-checks"]).toBe(true);
  });

  it("has an output in the classifier for each job", () => {
    expect(JOBS).toContain("core-native");
    expect(JOBS).toContain("core-fault-injection");
  });
});
