// Search latency across a handful of query shapes, with exact result counts. `GET /search` has no `source` filter and the index covers the whole dataset, so exact counts ride on a token unique to this run; everything else is source-scoped.

import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { cleanup, createTestContext } from "../../utils/setup.js";
import { measure } from "../../utils/timing.js";
import { pollUntil } from "../../utils/wait.js";
import { benchMarker, record, seedCorpus, warmTarget } from "./bench.js";
import { getLoadProfile } from "./profiles.js";
import { computeMetrics, type LoadMetrics } from "./results.js";

const profile = getLoadProfile();
const { corpusItems, batchSize, readSamples } = profile.bench;

const MARKER_EVERY = 4;
/** Samples per query shape. Enough for a p50 without spending the whole budget. */
const SAMPLES_PER_SHAPE = Math.max(3, Math.round(readSamples / 6));
/** Comfortably above the expected marked-item count so nothing is truncated. */
const SEARCH_LIMIT = Math.max(50, corpusItems);

// Newly written items can take a moment to become visible to search, so this polls for the expected count before measuring, and names the query and the count observed when the test ends first: a returned number a caller compares would report only a wrong count.
async function waitForIndexedCount(
  client: MarfaClient,
  query: string,
  expected: number,
  signal: AbortSignal,
): Promise<number> {
  let observed = 0;
  return pollUntil(
    () =>
      `the search index to surface ${String(expected)} items matching "${query}", ${String(observed)} surfaced`,
    async () => {
      const response = await client.search(query, { limit: SEARCH_LIMIT });
      observed = response.ok ? response.data.data.length : 0;
      return observed >= expected ? observed : undefined;
    },
    signal,
    500,
  );
}

describe("search at scale", () => {
  let ctx: TestContext;
  let client: MarfaClient;
  let marker = "";
  let markedCount = 0;
  let corpusSize = 0;

  beforeAll(async () => {
    ({ ctx, client } = await createTestContext("load", "search-scale"));
    const warmMs = await warmTarget(client);
    marker = benchMarker(ctx, "search");

    // A single type keeps the count assertions exact: every item's marker
    // lands in the same searchable field, so a miss is an index problem
    // rather than an untested question about which fields a type indexes.
    const seeded = await seedCorpus(client, ctx, {
      count: corpusItems,
      batchSize,
      marker,
      markerEvery: MARKER_EVERY,
      types: ["core.note"],
      seed: 3301,
    });

    corpusSize = seeded.ids.length;
    markedCount = seeded.markedIds.length;
    expect(seeded.errors).toBe(0);
    console.log(
      `  warm-up ${warmMs.toFixed(0)}ms, seeded ${corpusSize} notes ` +
        `(${markedCount} carrying the run marker) in ${(seeded.durationMs / 1000).toFixed(1)}s`,
    );
  });

  afterAll(async () => {
    await cleanup(ctx);
  });

  it("returns every item carrying the run-unique marker", async ({
    signal,
  }) => {
    const observed = await waitForIndexedCount(
      client,
      marker,
      markedCount,
      signal,
    );
    expect(observed).toBe(markedCount);
  });

  it("measures latency across query shapes", async () => {
    const shapes: { label: string; run: () => Promise<number> }[] = [
      {
        label: "unique-token",
        run: async () => {
          const response = await client.search(marker, { limit: SEARCH_LIMIT });
          if (!response.ok)
            throw new Error(`search failed: ${response.status}`);
          return response.data.data.length;
        },
      },
      {
        label: "unique-token+type",
        run: async () => {
          const response = await client.search(marker, {
            type: "core.note",
            limit: SEARCH_LIMIT,
          });
          if (!response.ok)
            throw new Error(`search failed: ${response.status}`);
          return response.data.data.length;
        },
      },
      {
        label: "common-word",
        run: async () => {
          const response = await client.search("project", { limit: 20 });
          if (!response.ok)
            throw new Error(`search failed: ${response.status}`);
          return response.data.data.length;
        },
      },
      {
        label: "two-word",
        run: async () => {
          const response = await client.search("quarterly review", {
            limit: 20,
          });
          if (!response.ok)
            throw new Error(`search failed: ${response.status}`);
          return response.data.data.length;
        },
      },
      {
        label: "no-match",
        run: async () => {
          const response = await client.search(`${marker}notpresent`, {
            limit: 20,
          });
          if (!response.ok)
            throw new Error(`search failed: ${response.status}`);
          return response.data.data.length;
        },
      },
    ];

    const breakdown: Record<string, LoadMetrics> = {};
    const allDurations: number[] = [];
    let errors = 0;
    let noMatchHits = -1;

    for (const shape of shapes) {
      const durations: number[] = [];
      for (let i = 0; i < SAMPLES_PER_SHAPE; i++) {
        try {
          const { result, durationMs } = await measure(shape.run);
          durations.push(durationMs);
          if (shape.label === "no-match") noMatchHits = result;
        } catch {
          errors++;
        }
      }
      allDurations.push(...durations);
      breakdown[shape.label] = computeMetrics(durations);
    }

    const result = await record({
      scenario: "load.search-scale.queries",
      profile,
      itemCount: corpusSize,
      durations: allDurations,
      errors,
      breakdown,
    });

    expect(errors).toBe(0);
    expect(noMatchHits).toBe(0);
    // Wide bound: this catches a hung index, not a service level.
    expect(result.metrics.p95).toBeLessThan(30_000);
  });

  it("narrows search by state without losing the marked set", async () => {
    const response = await client.search(marker, {
      state: "active",
      limit: SEARCH_LIMIT,
    });
    expect(response.ok).toBe(true);
    expect(response.data.data.length).toBe(markedCount);
    for (const hit of response.data.data) {
      expect(hit.item.state).toBe("active");
    }
  });
});
