import type { Unit } from "./figures.js";
import { failedCount, verdictOf, type FiguresFile } from "./report.js";
import { slowerCount, slowerText, type Comparison } from "./slower.js";

export const EVENT_NAME = "marfa nightly benchmark";

const SUFFIX: Record<Unit, string> = {
  ms: "ms",
  s: "s",
  MB: "mb",
  ratio: "ratio",
  per_s: "per_s",
  count: "count",
  cpu_s_per_min: "cpu_s_per_min",
};

export function propertyName(
  name: string,
  unit: Unit,
  stat: "p50" | "p95" | "value",
): string {
  return stat === "value"
    ? `${name}_${SUFFIX[unit]}`
    : `${name}_${stat}_${SUFFIX[unit]}`;
}

export interface BenchmarkEvent {
  api_key: string;
  event: string;
  distinct_id: string;
  timestamp: string;
  properties: Record<string, number | string | boolean | null>;
}

export function benchmarkEvent(
  file: FiguresFile,
  sender: { token: string; distinctId: string },
  comparison: Comparison | null = null,
): BenchmarkEvent {
  const verdict = verdictOf(file);
  const properties: BenchmarkEvent["properties"] = {
    // One fixed id for every night would otherwise make one person.
    $process_person_profile: false,
    commit: file.commit,
    run_id: file.runId,
    profile: file.profile,
    processor: file.host,
    items: file.items,
    passed: verdict.passed,
    failed_count: failedCount(file),
    rerun_count: verdict.rerun.length,
    rerun: verdict.rerun.join(", "),
  };
  // Left out rather than zero, which would read as nothing slower.
  if (comparison !== null) {
    properties.slower_count = slowerCount(comparison);
    properties.slower = comparison.slower.map(slowerText).join("; ");
  }
  for (const figure of file.figures) {
    // A figure that took no measurement has no value to send: its zero would read as the fastest night.
    if (figure.samples === 0 || !Number.isFinite(figure.value)) continue;
    if (figure.p95 !== null && figure.p50 !== null) {
      properties[propertyName(figure.name, figure.unit, "p50")] = figure.p50;
      properties[propertyName(figure.name, figure.unit, "p95")] = figure.p95;
    } else {
      properties[propertyName(figure.name, figure.unit, "value")] =
        figure.value;
    }
  }
  return {
    api_key: sender.token,
    event: EVENT_NAME,
    distinct_id: sender.distinctId,
    timestamp: file.date,
    properties,
  };
}

export function captureUrl(host: string): string {
  return `${host.replace(/\/+$/, "")}/i/v0/e/`;
}
