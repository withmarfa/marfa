import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { BulkItemInput, TestContext } from "../../client/types.js";
import {
  createTestContext,
  cleanup,
  getClientFromEnv,
} from "../../utils/setup.js";
import {
  PERF_SCALES,
  logPerf,
  measureSeries,
  seedWorkingSet,
  type PerfSeries,
} from "../../utils/perf.js";

// Thresholds are deliberately loose: an assertion is an order-of-magnitude sanity check, and tightening to SLO numbers would make the suite a flakiness generator without catching anything a loose bound misses.

// A warm read of a small page is sub-second on the database this suite targets, so a median past this means something structural regressed (a lost index, an N+1 hydration).
const READ_P50_CEILING_MS = 2_000;
/** The tail absorbs request queueing. */
const READ_P95_CEILING_MS = 5_000;

const scale = getClientFromEnv().perfScale;
const config = PERF_SCALES[scale];

let client: MarfaClient;
let ctx: TestContext;
let seededIds: string[] = [];

// Every seeded item carries this tag so the tag-filter benchmark reads a populated set.
const FILTER_TAG = "perf-query";

function buildSeedItem(index: number): BulkItemInput {
  // A mixed type distribution keeps the type-filter benchmark honest: filtering
  // on core.note has to actually exclude items rather than return everything.
  return index % 3 === 0
    ? {
        type: "core.bookmark",
        properties: {
          url: `https://example.com/perf/${String(index)}`,
          title: `Query perf bookmark ${String(index)}`,
        },
        tags: [FILTER_TAG],
      }
    : {
        type: "core.note",
        properties: {
          title: `Query perf note ${String(index)}`,
          body: `Seeded item ${String(index)} for read-path latency measurement.`,
        },
        tags: [FILTER_TAG],
      };
}

// Every call must have succeeded, so a series that is fast because the server is erroring cannot pass.
function assertHealthySeries(series: PerfSeries, runs: number): void {
  expect(series.errors).toBe(0);
  expect(series.samples.length).toBe(runs);
  expect(series.summary.p50).toBeLessThan(READ_P50_CEILING_MS);
  expect(series.summary.p95).toBeLessThan(READ_P95_CEILING_MS);
}

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("performance", "query"));

  seededIds = await seedWorkingSet(
    client,
    ctx,
    config.seedItems,
    buildSeedItem,
    {
      label: "query",
    },
  );
});

afterAll(async () => {
  await cleanup(ctx);
});

describe(`query performance (scale: ${scale})`, () => {
  it("point read by id", async () => {
    const series = await measureSeries(
      "GET /items/:id",
      async () => {
        // Rotate through the seeded set so a per-item cache cannot flatter the
        // measurement.
        const id = seededIds[Math.floor(Math.random() * seededIds.length)];
        const res = await client.getItem(id);
        return res.ok;
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("first page of a source-scoped list", async () => {
    const series = await measureSeries(
      "GET /items (page 1)",
      async () => {
        const res = await client.listItems({ source: ctx.source, limit: 20 });
        return res.ok && res.data.data.length > 0;
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("list filtered by type", async () => {
    const series = await measureSeries(
      "GET /items?type=core.note",
      async () => {
        const res = await client.listItems({
          source: ctx.source,
          type: "core.note",
          limit: 20,
        });
        return (
          res.ok && res.data.data.every((item) => item.type === "core.note")
        );
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("list filtered by tag", async () => {
    const series = await measureSeries(
      "GET /items?tags=…",
      async () => {
        const res = await client.listItems({
          source: ctx.source,
          tags: [FILTER_TAG],
          limit: 20,
        });
        return res.ok && res.data.data.length > 0;
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("list filtered by state", async () => {
    const series = await measureSeries(
      "GET /items?state=active",
      async () => {
        const res = await client.listItems({
          source: ctx.source,
          state: "active",
          limit: 20,
        });
        return res.ok && res.data.data.every((item) => item.state === "active");
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("find by address", async () => {
    // Twenty open tabs in one ask, half of them saved, each written as a browser would send it.
    const saved = Array.from(
      { length: 10 },
      (_, at) =>
        `https://www.example.com/perf/${String(at * 3)}/?utm_source=perf`,
    );
    const addresses = [
      ...saved,
      ...saved.map((url) =>
        `${url}#unsaved-${ctx.runId}`.replace("perf/", "perf/none-"),
      ),
    ];
    const series = await measureSeries(
      "POST /items/addresses (20 addresses)",
      async () => {
        const res = await client.findItemsByAddress({ addresses });
        return res.ok && res.data.data.length === addresses.length;
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });

  it("multi-id read in one round trip", async () => {
    // Twenty ids is the point where a client reaches for bulk-get instead of a
    // loop; the property worth measuring is that it stays one round trip rather
    // than degrading toward twenty sequential point reads.
    const ids = seededIds.slice(0, Math.min(20, seededIds.length));

    const series = await measureSeries(
      "POST /items/bulk-get (20 ids)",
      async () => {
        const res = await client.bulkGet(ids);
        return res.ok && res.data.data.length === ids.length;
      },
      { runs: config.runs },
    );

    logPerf(series);
    assertHealthySeries(series, config.runs);
  });
});
