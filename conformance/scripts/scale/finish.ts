/** Nothing here may stop the figures being kept: the earlier nights are looked for and the report sent inside their own guards. */
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { cpus } from "node:os";
import { resolve } from "node:path";
import { benchmarkEvent, captureUrl } from "../../src/utils/scale/posthog.js";
import {
  EXPECTED_STEPS,
  mergeFragments,
  renderComparison,
  renderSummary,
  verdictOf,
  type FiguresFile,
} from "../../src/utils/scale/report.js";
import type { Fragment } from "../../src/utils/scale/figures.js";
import {
  compareNights,
  type Comparison,
} from "../../src/utils/scale/slower.js";
import {
  log,
  readFirstRunAside,
  readFragment,
  REPORTS_DIR,
} from "./context.js";
import { profileName, readBaseline, storedNights } from "./nights.js";

const DISTINCT_ID = "marfa-nightly-benchmarks";
export const FIGURES_FILE = resolve(REPORTS_DIR, "figures.json");

function shouldSend(): boolean {
  return (
    process.env.GITHUB_EVENT_NAME === "schedule" ||
    process.env.MARFA_SCALE_SEND_REPORT === "true"
  );
}

interface Compared {
  previous: FiguresFile | null;
  comparison: Comparison | null;
  problem: string | null;
}

async function compareWithEarlier(file: FiguresFile): Promise<Compared> {
  try {
    const { nights, unread } = await storedNights();
    return {
      previous: nights[0] ?? null,
      comparison: compareNights(nights, file, readBaseline()),
      problem: unread > 0 ? `${unread} stored nights could not be read` : null,
    };
  } catch (error) {
    const reason = String(error).replace(/\s+/g, " ").trim().slice(0, 300);
    const problem = `the earlier nights could not be read: ${reason}`;
    return { previous: null, comparison: null, problem };
  }
}

async function sendReport(
  file: FiguresFile,
  comparison: Comparison | null,
): Promise<void> {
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
        benchmarkEvent(file, { token, distinctId: DISTINCT_ID }, comparison),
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

  const { previous, comparison, problem } = await compareWithEarlier(file);
  if (problem !== null) console.log(`::warning::Scale figures: ${problem}`);
  const summary = [
    renderComparison(comparison, file.host, problem),
    renderSummary(file, previous),
  ].join("\n");
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
  }
  console.log(summary);
  await sendReport(file, comparison);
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
