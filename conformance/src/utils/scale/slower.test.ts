import { describe, expect, it } from "vitest";
import kept from "./baseline.json" with { type: "json" };
import { CEILINGS, type Figure, type Unit } from "./figures.js";
import type { FiguresFile } from "./report.js";
import {
  compareNights,
  fixedNights,
  slowerCount,
  slowerText,
  type Baseline,
} from "./slower.js";

const A = "Processor A, 4 CPUs";
const B = "Processor B, 4 CPUs";

function figure(value: number, overrides: Partial<Figure> = {}): Figure {
  return {
    name: "folder_scan",
    unit: "s",
    value,
    p50: null,
    p95: null,
    samples: null,
    errors: 0,
    ceiling: null,
    issue: null,
    passed: true,
    note: null,
    ...overrides,
  };
}

function nightsOf(
  ...measured: [host: string, one: number | Figure][]
): FiguresFile[] {
  return measured.map(([host, one], index) => ({
    commit: "abc1234",
    runId: String(index),
    date: new Date(Date.UTC(2026, 11, 1 + index)).toISOString(),
    profile: "scale-250000-rust",
    host,
    items: 250_000,
    figures: [typeof one === "number" ? figure(one) : one],
    missingSteps: [],
    problems: [],
  }));
}

function baselineOf(
  middles: Record<string, number> = {},
  unit: Unit = "s",
): Baseline {
  return {
    profile: "scale-250000-rust",
    figures: {
      folder_scan: { from: "2026-11-19", to: "2026-11-30", unit, middles },
    },
  };
}

/** What the last of the nights reports, or null when it could not be compared. */
function reported(nights: FiguresFile[], baseline = baselineOf()) {
  const comparison = compareNights(
    nights.slice(0, -1),
    nights.at(-1)!,
    baseline,
  );
  return comparison === null ? null : comparison.slower.map(slowerText);
}

describe("comparing a night with earlier ones", () => {
  it("reports twice as slow as lately on the one night", () => {
    expect(reported(nightsOf([A, 10], [A, 10], [A, 20]))).toEqual([
      "folder_scan 2.00x lately",
    ]);
    expect(reported(nightsOf([A, 10], [A, 10], [A, 19]))).toEqual([]);
  });

  it("reports a smaller change once the middle of three nights holds it, each against its own processor", () => {
    const before: [string, number][] = [
      [A, 10],
      [A, 10],
      [B, 20],
      [B, 20],
    ];
    expect(reported(nightsOf(...before, [A, 13]))).toEqual([]);
    expect(reported(nightsOf(...before, [A, 13], [B, 20]))).toEqual([]);
    expect(reported(nightsOf(...before, [A, 13], [B, 26]))).toEqual([]);
    expect(reported(nightsOf(...before, [A, 13], [B, 26], [A, 15]))).toEqual([
      "folder_scan 1.30x lately",
    ]);
  });

  it("reports a slow creep against the fixed nights", () => {
    const creep = nightsOf([A, 12], [A, 12.5], [A, 13], [A, 13], [A, 13]);
    expect(reported(creep)).toEqual([]);
    expect(reported(creep, baselineOf({ [A]: 10 }))).toEqual([
      "folder_scan 1.30x since November",
    ]);
  });

  it("counts a figure slower by both comparisons once", () => {
    const nights = nightsOf([A, 10], [A, 10], [A, 20]);
    const comparison = compareNights(
      nights.slice(0, 2),
      nights[2],
      baselineOf({ [A]: 10 }),
    )!;
    expect(comparison.slower).toHaveLength(2);
    expect(slowerCount(comparison)).toBe(1);
  });

  it("compares nothing on a processor never seen before or seen once", () => {
    expect(reported(nightsOf([A, 10], [A, 10], [B, 90]))).toBeNull();
    expect(reported(nightsOf([A, 10], [B, 10], [B, 90]))).toBeNull();
  });

  it("compares nothing with a night of another profile or a baseline of another unit", () => {
    const nights = nightsOf([A, 10], [A, 10], [A, 20]);
    nights[0].profile = "scale-1000-rust";
    expect(reported(nights)).toBeNull();
    expect(reported(nights, baselineOf({ [A]: 10 }, "ms"))).toBeNull();
  });

  it("leaves out a figure that failed or took no samples, tonight and before", () => {
    const failed = figure(1, { errors: 1 });
    const empty = figure(0, { samples: 0 });
    expect(reported(nightsOf([A, 10], [A, 10], [A, failed]))).toBeNull();
    expect(reported(nightsOf([A, 10], [A, 10], [A, empty]))).toBeNull();
    expect(
      reported(nightsOf([A, 10], [A, 10], [A, failed], [A, empty], [A, 11])),
    ).toEqual([]);
  });

  it("leaves a time under 5 ms to its ceiling", () => {
    const ms = (p50: number) => figure(p50 * 3, { unit: "ms", p50 });
    expect(reported(nightsOf([A, ms(1)], [A, ms(1)], [A, ms(4.9)]))).toEqual(
      [],
    );
    expect(reported(nightsOf([A, ms(1)], [A, ms(1)], [A, ms(5)]))).toEqual([
      "folder_scan 5.00x lately",
    ]);
  });

  it("ignores a figure where more is not worse", () => {
    const rate = (value: number) => figure(value, { unit: "per_s" });
    expect(reported(nightsOf([A, rate(1)], [A, rate(1)], [A, rate(9)]))).toBe(
      null,
    );
  });
});

describe("the fixed nights", () => {
  it("hold each processor's middle over the days asked for", () => {
    const nights = nightsOf([A, 90], [A, 10], [B, 7], [A, 12], [A, 90]);
    expect(
      fixedNights(nights, "folder_scan", "2026-12-02", "2026-12-04"),
    ).toEqual({
      from: "2026-12-02",
      to: "2026-12-04",
      unit: "s",
      middles: { [A]: 11 },
    });
    expect(
      fixedNights(nights, "folder_scan", "2026-12-03", "2026-12-03"),
    ).toBeNull();
  });

  it("are kept only for figures the night still measures", () => {
    expect(
      Object.keys(kept.figures).filter((name) => !(name in CEILINGS)),
    ).toEqual([]);
  });
});
