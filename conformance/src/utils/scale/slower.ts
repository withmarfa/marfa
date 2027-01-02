import { percentile } from "../timing.js";
import type { Unit } from "./figures.js";
import type { FiguresFile } from "./report.js";

/** The fixed nights a figure is compared with, and its middle value over them on each processor. */
export interface FixedNights {
  from: string;
  to: string;
  unit: Unit;
  middles: Record<string, number>;
}

export interface Baseline {
  profile: string;
  figures: Partial<Record<string, FixedNights>>;
}

export interface Slower {
  figure: string;
  unit: Unit;
  times: number;
  since: string;
  tonight: number;
  usual: number;
}

export interface Comparison {
  compared: number;
  slower: Slower[];
}

const MORE_IS_WORSE: readonly Unit[] = ["ms", "s", "cpu_s_per_min", "MB"];
const TOO_SHORT_TO_NOTICE_MS = 5;
const RECENT_NIGHTS = 5;
const FEWEST_NIGHTS = 2;
const SMOOTHED_NIGHTS = 3;
const SLOWER = 1.25;
const SLOWER_AT_ONCE = 2;

function median(values: number[]): number {
  return percentile(
    [...values].sort((a, b) => a - b),
    50,
  );
}

function present(value: number | null): value is number {
  return value !== null;
}

/** Null for a figure that failed or measured nothing, whose zero would read as the fastest night. */
function middleOf(night: FiguresFile, name: string, unit: Unit): number | null {
  const figure = night.figures.find((one) => one.name === name);
  if (
    figure === undefined ||
    figure.unit !== unit ||
    figure.errors > 0 ||
    figure.samples === 0
  ) {
    return null;
  }
  const middle = figure.p50 ?? figure.value;
  return Number.isFinite(middle) && middle > 0 ? middle : null;
}

function usualOf(middles: (number | null)[]): number | null {
  const measured = middles.filter(present);
  return measured.length < FEWEST_NIGHTS ? null : median(measured);
}

function slowerBy(ratios: (number | null)[]): number | null {
  const tonight = ratios.at(-1) ?? null;
  if (tonight === null) return null;
  if (tonight >= SLOWER_AT_ONCE) return tonight;
  const last = ratios.filter(present).slice(-SMOOTHED_NIGHTS);
  const smoothed = median(last);
  return last.length === SMOOTHED_NIGHTS && smoothed > SLOWER ? smoothed : null;
}

function sinceMonth(nights: FixedNights): string {
  const month = new Date(nights.from).toLocaleString("en-US", {
    month: "long",
    timeZone: "UTC",
  });
  return `since ${month}`;
}

/** Null when nothing could be compared, which is not the same as nothing slower. */
export function compareNights(
  earlier: FiguresFile[],
  tonight: FiguresFile,
  baseline: Baseline,
): Comparison | null {
  const nights = [
    ...earlier
      .filter((night) => night.profile === tonight.profile)
      .sort((a, b) => a.date.localeCompare(b.date)),
    tonight,
  ];
  const compared = new Set<string>();
  const slower: Slower[] = [];

  for (const { name, unit } of tonight.figures) {
    if (!MORE_IS_WORSE.includes(unit)) continue;
    const middles = nights.map((night) => middleOf(night, name, unit));
    const middle = middles.at(-1) ?? null;
    if (middle === null) continue;
    const tooShort = (value: number) =>
      unit === "ms" && value < TOO_SHORT_TO_NOTICE_MS;

    const lately = nights.map((night, index) =>
      usualOf(
        middles
          .slice(0, index)
          .filter((value, i) => value !== null && nights[i].host === night.host)
          .slice(-RECENT_NIGHTS),
      ),
    );
    const comparisons: [string, (number | null)[]][] = [["lately", lately]];
    const fixed = baseline.figures[name];
    if (baseline.profile === tonight.profile && fixed?.unit === unit) {
      comparisons.push([
        sinceMonth(fixed),
        nights.map((night) => fixed.middles[night.host] ?? null),
      ]);
    }

    for (const [since, usuals] of comparisons) {
      const usual = usuals.at(-1) ?? null;
      if (usual === null) continue;
      compared.add(name);
      if (tooShort(middle)) continue;
      const times = slowerBy(
        middles.map((value, index) => {
          const against = usuals[index];
          if (value === null || against === null) return null;
          return tooShort(value) ? 1 : value / against;
        }),
      );
      if (times === null) continue;
      slower.push({ figure: name, unit, times, since, tonight: middle, usual });
    }
  }
  return compared.size === 0 ? null : { compared: compared.size, slower };
}

export function slowerCount(comparison: Comparison): number {
  return new Set(comparison.slower.map((one) => one.figure)).size;
}

export function slowerText(one: Slower): string {
  return `${one.figure} ${one.times.toFixed(2)}x ${one.since}`;
}

/** The days are ISO dates, and both count. Null when no processor ran the figure on enough of those nights. */
export function fixedNights(
  nights: FiguresFile[],
  name: string,
  from: string,
  to: string,
): FixedNights | null {
  const within = nights.filter((night) => {
    const day = night.date.slice(0, 10);
    return night.host !== "" && day >= from && day <= to;
  });
  const unit = within
    .flatMap((night) => night.figures)
    .find((figure) => figure.name === name)?.unit;
  if (unit === undefined || !MORE_IS_WORSE.includes(unit)) return null;
  const middles: Record<string, number> = {};
  for (const host of [...new Set(within.map((night) => night.host))].sort()) {
    const usual = usualOf(
      within
        .filter((night) => night.host === host)
        .map((night) => middleOf(night, name, unit)),
    );
    if (usual !== null) middles[host] = Number(usual.toPrecision(4));
  }
  return Object.keys(middles).length === 0 ? null : { from, to, unit, middles };
}
