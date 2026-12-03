// Bounded benchmarks, not stress tests: nothing here searches for a breaking point.
// The target may be cold, so `warmTarget()` absorbs start-up cost in `beforeAll`. Suites scope reads to their own credential `source` and keep concurrency low so one does not starve the rest.
// Item creation costs the same however it is batched and does not speed up with parallel writers, so corpus sizes come from the profile.

import type { MarfaClient } from "../../client/api.js";
import type { BulkItemInput, TestContext } from "../../client/types.js";
import { Corpus } from "../../generators/corpus.js";
import { trackItem } from "../../utils/setup.js";
import { measure } from "../../utils/timing.js";
import type { LoadProfile } from "./profiles.js";
import {
  computeMetrics,
  logResult,
  saveLoadResult,
  type LoadMetrics,
  type LoadResult,
  type LoadThreshold,
} from "./results.js";

// A backstop: if a run is killed mid-flight, `pnpm load:cleanup` sweeps whatever is left by this tag.
export const LOAD_TAG = "env:test";

// Bulk bodies are size-capped server-side, below what a few hundred generated items serialize to, so batches split to stay under this budget whatever `batchSize` says.
const MAX_BATCH_BYTES = 256_000;

const DEFAULT_TYPES = [
  "core.note",
  "core.bookmark",
  "core.task",
  "core.highlight",
] as const;

// A response this fast means the server is serving; anything slower on a small payload is start-up, not steady state.
const WARM_THRESHOLD_MS = 2_000;
const WARM_MAX_PROBES = 8;

// Suites call this once in `beforeAll` and never fold the result into a metric: start-up is a property of how the server was brought up, not of the operation under test.
export async function warmTarget(client: MarfaClient): Promise<number> {
  const start = performance.now();
  let previousMs = Number.POSITIVE_INFINITY;

  for (let probe = 0; probe < WARM_MAX_PROBES; probe++) {
    const { durationMs } = await measure(() => client.listItems({ limit: 1 }));
    if (durationMs < WARM_THRESHOLD_MS && previousMs < WARM_THRESHOLD_MS) break;
    previousMs = durationMs;
  }

  return performance.now() - start;
}

export interface SeedCorpusOptions {
  count: number;
  batchSize: number;
  marker?: string;
  markerEvery?: number;
  seed?: number;
  tags?: string[];
  types?: readonly string[];
  bodyWords?: number;
}

export interface SeededCorpus {
  ids: string[];
  idsByType: Record<string, string[]>;
  markedIds: string[];
  durationMs: number;
  batchDurationsMs: number[];
  /** Items the server rejected. Non-zero means a generator/schema mismatch. */
  errors: number;
}

function chunkItems(
  items: BulkItemInput[],
  batchSize: number,
): BulkItemInput[][] {
  const chunks: BulkItemInput[][] = [];
  let current: BulkItemInput[] = [];
  let currentBytes = 0;

  for (const item of items) {
    const bytes = JSON.stringify(item).length;
    const wouldOverflow =
      current.length >= batchSize ||
      (current.length > 0 && currentBytes + bytes > MAX_BATCH_BYTES);
    if (wouldOverflow) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(item);
    currentBytes += bytes;
  }

  if (current.length > 0) chunks.push(current);
  return chunks;
}

function propertiesFor(
  type: string,
  index: number,
  corpus: Corpus,
  bodyWords: number,
  markerText: string,
): Record<string, unknown> {
  const suffix = markerText ? ` ${markerText}` : "";
  switch (type) {
    case "core.bookmark":
      return {
        url: corpus.url(),
        title: corpus.title(),
        description: corpus.sentence() + suffix,
      };
    case "core.task":
      return {
        title: corpus.title(),
        description: corpus.sentence() + suffix,
        status: "not_started",
        priority: ["low", "medium", "high"][index % 3],
      };
    case "core.highlight": {
      const start = index * 100;
      return {
        text: corpus.sentence() + suffix,
        color: ["yellow", "green", "blue", "pink"][index % 4],
        locator_type: "offset",
        start_location: String(start),
        end_location: String(start + 200),
      };
    }
    default:
      return { title: corpus.title(), body: corpus.body(bodyWords) + suffix };
  }
}

// Bodies are deliberately short: item write cost on a small target is dominated by the per-item price, so long bodies would buy seeding time without making the benchmark more representative.
export async function seedCorpus(
  client: MarfaClient,
  ctx: TestContext,
  options: SeedCorpusOptions,
): Promise<SeededCorpus> {
  const {
    count,
    batchSize,
    marker,
    markerEvery = 4,
    seed = 42,
    tags = [],
    types = DEFAULT_TYPES,
    bodyWords = 25,
  } = options;

  const corpus = new Corpus({ seed });
  const markedSourceIds = new Set<string>();
  const typeBySourceId = new Map<string, string>();

  const items: BulkItemInput[] = Array.from({ length: count }, (_, i) => {
    const type = types[i % types.length];
    const carriesMarker = Boolean(marker) && i % markerEvery === 0;
    const sourceId = `bench-${ctx.runId}-${i}`;
    if (carriesMarker) markedSourceIds.add(sourceId);
    typeBySourceId.set(sourceId, type);
    return {
      type,
      properties: propertiesFor(
        type,
        i,
        corpus,
        bodyWords,
        carriesMarker ? (marker ?? "") : "",
      ),
      source_id: sourceId,
      tags: [LOAD_TAG, ...tags],
    };
  });

  const chunks = chunkItems(items, batchSize);
  const ids: string[] = [];
  const idsByType: Record<string, string[]> = {};
  const markedIds: string[] = [];
  const batchDurationsMs: number[] = [];
  let errors = 0;
  const start = performance.now();

  for (const chunk of chunks) {
    const { result, durationMs } = await measure(() =>
      // `create_only` keeps a re-run from silently updating items a previous
      // run left behind; `atomic: false` reports per-item outcomes so a single
      // bad item does not discard the whole batch.
      client.bulkItems({ items: chunk, mode: "create_only", atomic: false }),
    );
    batchDurationsMs.push(durationMs);

    if (!result.ok) {
      errors += chunk.length;
      continue;
    }

    for (const entry of result.data.results) {
      // `errored` and `skipped` outcomes carry no id. Errors are counted from
      // the response's own tally below, so nothing is added here.
      if (!entry.id) continue;
      const sourceId = chunk[entry.index]?.source_id;
      const type = sourceId
        ? (typeBySourceId.get(sourceId) ?? "unknown")
        : "unknown";
      ids.push(entry.id);
      (idsByType[type] ??= []).push(entry.id);
      if (sourceId && markedSourceIds.has(sourceId)) markedIds.push(entry.id);
      trackItem(ctx, entry.id);
    }
    errors += result.data.counts.errored;
  }

  return {
    ids,
    idsByType,
    markedIds,
    durationMs: performance.now() - start,
    batchDurationsMs,
    errors,
  };
}

export interface BuildResultInput {
  scenario: string;
  profile: LoadProfile;
  itemCount: number;
  durations: number[];
  errors?: number;
  throughput?: number;
  threshold?: LoadThreshold;
  breakdown?: Record<string, LoadMetrics>;
}

export function buildResult(input: BuildResultInput): LoadResult {
  return {
    scenario: input.scenario,
    profile: input.profile.name,
    itemCount: input.itemCount,
    timestamp: new Date().toISOString(),
    metrics: computeMetrics(
      input.durations,
      input.errors ?? 0,
      input.throughput,
    ),
    threshold: input.threshold,
    breakdown: input.breakdown,
  };
}

export async function emitResult(result: LoadResult): Promise<void> {
  logResult(result);
  await saveLoadResult(result);
}

export async function record(input: BuildResultInput): Promise<LoadResult> {
  const result = buildResult(input);
  await emitResult(result);
  return result;
}

// `GET /search` exposes no `source` filter, so a suite asserting on result counts searches for a token only its own corpus holds. Letters only: it must survive tokenization intact.
export function benchMarker(ctx: TestContext, label: string): string {
  return `zq${label}${ctx.runId.replace(/[^a-z0-9]/gi, "")}`.toLowerCase();
}

// Deterministic, so two runs of a suite read the same items.
export function sampleIds(ids: readonly string[], n: number): string[] {
  if (ids.length === 0) return [];
  const stride = Math.max(1, Math.floor(ids.length / Math.max(1, n)));
  return Array.from({ length: n }, (_, i) => ids[(i * stride) % ids.length]);
}

export interface ExportStreamStats {
  status: number;
  headerMs: number;
  firstByteMs: number;
  totalMs: number;
  bytes: number;
  lines: number;
}

// The client in `src/client/` buffers the whole body before returning, which hides what an export benchmark measures, so this reads the body incrementally.
export async function streamExport(
  apiUrl: string,
  apiKey: string,
  params: Record<string, string>,
): Promise<ExportStreamStats> {
  const query = new URLSearchParams(params).toString();
  const start = performance.now();
  const response = await fetch(`${apiUrl}/export${query ? `?${query}` : ""}`, {
    headers: { Authorization: `Bearer ${apiKey}` },
  });
  const headerMs = performance.now() - start;

  let bytes = 0;
  let lines = 0;
  let firstByteMs = headerMs;

  if (response.body) {
    const reader = response.body.getReader();
    let sawFirstChunk = false;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (!sawFirstChunk) {
        firstByteMs = performance.now() - start;
        sawFirstChunk = true;
      }
      bytes += value.byteLength;
      for (const byte of value) if (byte === 0x0a) lines++;
    }
  }

  return {
    status: response.status,
    headerMs,
    firstByteMs,
    totalMs: performance.now() - start,
    bytes,
    lines,
  };
}
