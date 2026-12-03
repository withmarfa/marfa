import type { MarfaClient } from "../client/api.js";
import type {
  BulkItemInput,
  PerfResult,
  TestContext,
} from "../client/types.js";
import { trackItem } from "./setup.js";
import { measure, percentile } from "./timing.js";

export interface PerfSeries {
  summary: PerfResult;
  samples: number[];
  errors: number;
}

export async function measureSeries(
  name: string,
  fn: () => Promise<boolean>,
  options: { runs: number },
): Promise<PerfSeries> {
  const samples: number[] = [];
  let errors = 0;

  for (let i = 0; i < options.runs; i++) {
    const { result, durationMs } = await measure(fn);
    if (!result) errors++;
    samples.push(durationMs);
  }

  samples.sort((a, b) => a - b);
  return { summary: summarize(name, samples), samples, errors };
}

export function summarize(name: string, durations: number[]): PerfResult {
  const sorted = [...durations].sort((a, b) => a - b);
  if (sorted.length === 0) {
    return { name, runs: 0, min: 0, max: 0, mean: 0, p50: 0, p95: 0, p99: 0 };
  }
  return {
    name,
    runs: sorted.length,
    min: sorted[0],
    max: sorted[sorted.length - 1],
    mean: sorted.reduce((sum, d) => sum + d, 0) / sorted.length,
    p50: percentile(sorted, 50),
    p95: percentile(sorted, 95),
    p99: percentile(sorted, 99),
  };
}

export function logPerf(series: PerfSeries, note?: string): void {
  const s = series.summary;
  const suffix = [
    series.errors > 0 ? `${String(series.errors)} errors` : "",
    note ?? "",
  ]
    .filter(Boolean)
    .join(" | ");
  console.log(
    `  ${s.name.padEnd(34)} n=${String(s.runs).padStart(3)} ` +
      `p50=${s.p50.toFixed(0).padStart(5)}ms p95=${s.p95.toFixed(0).padStart(5)}ms ` +
      `p99=${s.p99.toFixed(0).padStart(5)}ms max=${s.max.toFixed(0).padStart(5)}ms` +
      (suffix ? `  (${suffix})` : ""),
  );
}

export interface PerfScaleConfig {
  runs: number;
  seedItems: number;
  volumeSteps: number[];
  blobRuns: number;
}

export const PERF_SCALES: Record<
  "small" | "medium" | "large",
  PerfScaleConfig
> = {
  small: { runs: 12, seedItems: 30, volumeSteps: [40, 80, 120], blobRuns: 5 },
  medium: {
    runs: 20,
    seedItems: 80,
    volumeSteps: [100, 200, 300],
    blobRuns: 8,
  },
  large: {
    runs: 30,
    seedItems: 150,
    volumeSteps: [200, 400, 600],
    blobRuns: 12,
  },
};

export async function seedWorkingSet(
  client: MarfaClient,
  ctx: TestContext,
  count: number,
  build: (index: number) => BulkItemInput,
  options: { batchSize?: number; label?: string } = {},
): Promise<string[]> {
  const { batchSize = 40, label = "seed" } = options;
  const ids: string[] = [];

  for (let offset = 0; offset < count; offset += batchSize) {
    const size = Math.min(batchSize, count - offset);
    const items = Array.from({ length: size }, (_, i) => {
      const index = offset + i;
      return {
        ...build(index),
        source_id: `${ctx.runId}-${label}-${String(index)}`,
      };
    });

    const res = await client.bulkItems({ items, mode: "create_only" });
    if (!res.ok) {
      throw new Error(
        `seedWorkingSet: bulk create failed with status ${String(res.status)}: ${JSON.stringify(res.error)}`,
      );
    }
    if (res.data.counts.errored > 0) {
      const first = res.data.results.find((r) => r.outcome === "errored");
      throw new Error(
        `seedWorkingSet: ${String(res.data.counts.errored)} of ${String(size)} items errored (first: ${JSON.stringify(first?.error)})`,
      );
    }
    for (const entry of res.data.results) {
      if (entry.id) {
        ids.push(entry.id);
        trackItem(ctx, entry.id);
      }
    }
  }

  return ids;
}
