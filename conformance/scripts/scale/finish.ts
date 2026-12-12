/** Nothing here may stop the figures being kept: the previous night is looked for and the report sent inside their own guards. */
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { cpus } from "node:os";
import { resolve } from "node:path";
import { benchmarkEvent, captureUrl } from "../../src/utils/scale/posthog.js";
import {
  pickLiveArtifact,
  pickPreviousRuns,
} from "../../src/utils/scale/previous.js";
import {
  EXPECTED_STEPS,
  mergeFragments,
  parseFiguresFile,
  renderSummary,
  verdictOf,
  type FiguresFile,
} from "../../src/utils/scale/report.js";
import type { Fragment } from "../../src/utils/scale/figures.js";
import {
  log,
  readFirstRunAside,
  readFragment,
  REPORTS_DIR,
  targetItems,
} from "./context.js";
import { tempFolder } from "../../src/utils/temp-folder.js";

const DISTINCT_ID = "marfa-nightly-benchmarks";
export const FIGURES_FILE = resolve(REPORTS_DIR, "figures.json");

/** The first Rust night starts a new baseline, since the nights before it measured another program. */
function profileName(): string {
  return `scale-${targetItems()}-rust`;
}

const RUNS_TO_SEARCH = 15;

function gh(args: string[]): unknown {
  return JSON.parse(execFileSync("gh", args, { encoding: "utf8" })) as unknown;
}

function previousNight(): FiguresFile | null {
  const repo = process.env.GITHUB_REPOSITORY;
  if (!repo || !process.env.GH_TOKEN) return null;
  let directory: string | undefined;
  try {
    const runs = pickPreviousRuns(
      gh([
        "api",
        `repos/${repo}/actions/workflows/benchmarks.yml/runs?branch=main&status=completed&per_page=${RUNS_TO_SEARCH}`,
      ]),
      process.env.GITHUB_RUN_ID ?? "",
    );
    let found: number | undefined;
    for (const runId of runs) {
      const artifact = pickLiveArtifact(
        gh([
          "api",
          `repos/${repo}/actions/runs/${runId}/artifacts?name=scale-figures`,
        ]),
      );
      if (artifact !== null) {
        found = runId;
        break;
      }
    }
    if (found === undefined) return null;
    directory = tempFolder("scale-previous-");
    execFileSync(
      "gh",
      [
        "run",
        "download",
        String(found),
        "--repo",
        repo,
        "--name",
        "scale-figures",
        "--dir",
        directory,
      ],
      { stdio: "pipe" },
    );
    const file = resolve(directory, "figures.json");
    if (!existsSync(file)) return null;
    const previous = parseFiguresFile(readFileSync(file, "utf8"));
    if (previous !== null && previous.profile !== profileName()) {
      log(
        `the previous night ran profile ${previous.profile || "unknown"}, so tonight starts a new baseline`,
      );
      return null;
    }
    return previous;
  } catch (error) {
    log(`could not read the previous night: ${String(error).slice(0, 300)}`);
    return null;
  } finally {
    if (directory !== undefined)
      rmSync(directory, { recursive: true, force: true });
  }
}

function shouldSend(): boolean {
  return (
    process.env.GITHUB_EVENT_NAME === "schedule" ||
    process.env.MARFA_SCALE_SEND_REPORT === "true"
  );
}

async function sendReport(file: FiguresFile): Promise<void> {
  if (!shouldSend()) {
    log(
      "not a scheduled run and no report was asked for; nothing sent to PostHog",
    );
    return;
  }
  const host = process.env.BENCHMARK_POSTHOG_HOST;
  const token = process.env.BENCHMARK_POSTHOG_PROJECT_TOKEN;
  if (!host || !token) {
    console.log(
      "::notice::BENCHMARK_POSTHOG_HOST or BENCHMARK_POSTHOG_PROJECT_TOKEN is not set; the night was not sent to PostHog.",
    );
    return;
  }
  try {
    const response = await fetch(captureUrl(host), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(
        benchmarkEvent(file, { token, distinctId: DISTINCT_ID }),
      ),
      signal: AbortSignal.timeout(20_000),
    });
    if (!response.ok) {
      console.log(
        `::warning::PostHog answered ${response.status} to the nightly report.`,
      );
    } else {
      log("sent the night to PostHog");
    }
  } catch (error) {
    console.log(
      `::warning::The nightly report did not reach PostHog: ${String(error).slice(0, 200)}`,
    );
  }
}

function hostName(): string {
  const found = cpus();
  return `${found[0]?.model.trim() ?? "an unknown CPU"}, ${found.length} CPUs`;
}

export async function finish(): Promise<void> {
  mkdirSync(REPORTS_DIR, { recursive: true });
  const whole: Fragment[] = [];
  const partial: Fragment[] = [];
  for (const step of EXPECTED_STEPS) {
    let done = readFragment(step);
    if (done === null) {
      // A rerun the step's timeout ended leaves no whole fragment; the first run, which missed, is what the night is judged on.
      done = readFirstRunAside(step);
      if (done !== null) {
        log(`step ${step} ended during its rerun; its first run is judged`);
      }
    }
    if (done !== null) whole.push(done);
    const part = readFragment(step, true);
    if (part !== null) partial.push(part);
  }
  const file = mergeFragments(
    whole,
    {
      commit: (process.env.GITHUB_SHA ?? "local").slice(0, 12),
      runId: process.env.GITHUB_RUN_ID ?? "local",
      date: new Date().toISOString(),
      profile: profileName(),
      host: hostName(),
    },
    EXPECTED_STEPS,
    partial,
  );
  writeFileSync(FIGURES_FILE, JSON.stringify(file, null, 2));

  const summary = renderSummary(file, previousNight());
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
  }
  console.log(summary);
  await sendReport(file);
}

export function judge(): void {
  if (!existsSync(FIGURES_FILE)) {
    throw new Error("no figures.json: the merge step did not run");
  }
  const file = JSON.parse(readFileSync(FIGURES_FILE, "utf8")) as FiguresFile;
  const verdict = verdictOf(file);
  if (verdict.rerun.length > 0) {
    console.log(
      `::warning::A time figure missed its ceiling on the first run and was measured again: ${verdict.rerun.join(", ")}.`,
    );
  }
  if (verdict.passed) {
    log(
      verdict.rerun.length > 0
        ? "every figure is within its ceiling, some only on a rerun"
        : "every figure is within its ceiling",
    );
    return;
  }
  const reasons = [
    ...verdict.failedFigures.map((name) => `${name} missed its ceiling`),
    ...verdict.missingSteps.map((step) => `step ${step} left no figures`),
    ...verdict.problems,
  ];
  console.log(`::error::The scale benchmark failed: ${reasons.join("; ")}`);
  process.exitCode = 1;
}
