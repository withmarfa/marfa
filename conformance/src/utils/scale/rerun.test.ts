import { describe, expect, it } from "vitest";
import { distribution, fragmentOf, scalar } from "./figures.js";
import { mergeFragments, verdictOf } from "./report.js";
import { settleRerun, worthRunningAgain } from "./rerun.js";

const run = {
  commit: "e38569c6aad1",
  runId: "48099231546",
  date: "2026-12-08T20:02:19.073Z",
  profile: "scale-250000-rust",
  host: "AMD EPYC 9V74 80-Core Processor, 4 CPUs",
};

const seed = (rate: number) =>
  fragmentOf("seed", [scalar("seed_rate", "per_s", rate)]);
const folder = (firstSync: number) =>
  fragmentOf("folder", [
    scalar("folder_first_sync", "s", firstSync),
    scalar("folder_notes_synced", "count", 10_000),
  ]);

function verdictAfterRerun(first: number, second: number) {
  const settled = worthRunningAgain(folder(first))
    ? settleRerun(folder(first), folder(second))
    : folder(first);
  return verdictOf(mergeFragments([seed(880.8), settled], run, []), {});
}

describe("the night of 8 December", () => {
  // Seeded at 880.8 items a second; the first sync took 455.4 s against a 400 s ceiling, and 196.8 s when the same job ran again.
  it("passes: the first sync missed once and met its ceiling on the rerun", () => {
    const verdict = verdictAfterRerun(455.4, 196.8);
    expect(verdict.passed).toBe(true);
    expect(verdict.rerun).toEqual(["folder_first_sync"]);
  });

  it("is judged on its own measurements, not on a seed rate that did not show the slowdown", () => {
    const verdict = verdictOf(
      mergeFragments([seed(880.8), folder(455.4)], run, []),
      {},
    );
    expect(verdict.failedFigures).toEqual(["folder_first_sync"]);
  });
});

describe("a real slowdown", () => {
  it("fails when the first sync is 2.8 times slower on both runs", () => {
    const slowed = 196.8 * 2.8;
    const verdict = verdictAfterRerun(slowed, slowed * 1.02);
    expect(verdict.passed).toBe(false);
    expect(verdict.failedFigures).toEqual(["folder_first_sync"]);
  });
});

describe("worthRunningAgain", () => {
  it("is false for a step that met every ceiling", () => {
    expect(worthRunningAgain(folder(200))).toBe(false);
  });

  it("is true when the only miss is a time ceiling", () => {
    expect(worthRunningAgain(folder(455.4))).toBe(true);
  });

  it("is false when a time figure missed with errors, which a second run must not hide", () => {
    const failed = fragmentOf("folder", [
      scalar("folder_first_sync", "s", 455.4, { errors: 1 }),
    ]);
    expect(worthRunningAgain(failed)).toBe(false);
  });

  it("is false when a figure beside the time miss failed another way", () => {
    const failed = fragmentOf("device", [
      scalar("device_hydrate", "s", 120),
      scalar("device_follow_change", "ms", 50, { errors: 2 }),
    ]);
    expect(worthRunningAgain(failed)).toBe(false);
  });

  it("is false for a distribution with too few samples to judge", () => {
    const few = fragmentOf("reads", [
      distribution("search_common", "ms", [900, 900, 900]),
    ]);
    expect(worthRunningAgain(few)).toBe(false);
  });
});

describe("settleRerun", () => {
  it("takes only the missed figure from the rerun and notes what the first run measured", () => {
    const first = folder(455.4);
    const second = fragmentOf("folder", [
      scalar("folder_first_sync", "s", 196.8),
      scalar("folder_notes_synced", "count", 9_999, { errors: 1 }),
    ]);
    const settled = settleRerun(first, second);
    expect(settled.figures.map((figure) => figure.name)).toEqual([
      "folder_first_sync",
      "folder_notes_synced",
    ]);
    expect(settled.figures[0]).toMatchObject({
      value: 196.8,
      passed: true,
      firstRun: 455.4,
      note: "rerun after the first run missed its ceiling",
    });
    expect(settled.figures[1]).toEqual(first.figures[1]);
  });

  it("keeps the first run's figure when the rerun measured none of that name", () => {
    const settled = settleRerun(folder(455.4), fragmentOf("folder", []));
    expect(settled.figures[0]).toEqual(folder(455.4).figures[0]);
  });

  it("keeps a figure that met its ceiling on the first run, whatever the rerun read", () => {
    const first = fragmentOf("reads", [
      scalar("server_restart", "ms", 2_500),
      scalar("rss_at_rest", "MB", 100),
    ]);
    const second = fragmentOf("reads", [
      scalar("server_restart", "ms", 1_000),
      scalar("rss_at_rest", "MB", 900),
    ]);
    const settled = settleRerun(first, second);
    expect(settled.figures[1]).toEqual(first.figures[1]);
    expect(settled.figures[0]).toMatchObject({ value: 1_000, firstRun: 2_500 });
  });
});
