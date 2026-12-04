import { randomBytes } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { HOLD, queue, seed } from "../../utils/bulk-jobs.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  operatorOf,
  quiet,
  runJob,
  writerOf,
} from "../../utils/moved-clock.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import { heldWhenHealthAnswered } from "../../utils/held-when-answered.js";
import { NEVER_MS, QUIET_TUNING, tuning } from "../../utils/tuning.js";

// `heldWhenHealthAnswered` witnesses that health answers between two steps of each job.
let server: FreshServer;

/** Notes enough that each job has dozens of steps between its two holds. */
const ROWS = 4_000;
const TAG = "long-job-health";
const BOOT_HOOK_MS = 900_000;

const working = (): MarfaClient => writerOf(server);

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);

  server = await bootFreshServer("long-job-health", {
    ...DISK_ONLY,
    ...tuning(...QUIET_TUNING, `interval.blob-orphans=${NEVER_MS}`),
  });
  await quiet(server, ["version-thinning", "blob-orphans"], signal);
  await seed(working(), TAG, ROWS);
  // Three updates each leave three earlier versions, so every note is a
  // candidate for version thinning that its policy keeps whole.
  for (const pass of [1, 2, 3]) {
    const done = await working().pollBulkActionToTerminal(
      await queue(working(), {
        action: "update_properties",
        patch: { pass },
        filter: { tags: [TAG] },
        max_items: ROWS,
      }),
      signal,
    );
    expect(done).toMatchObject({ status: "completed", processed: ROWS });
  }
}, BOOT_HOOK_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

describe("GET /health while a long job runs", () => {
  it("is answered between two pages of an NDJSON export", async ({
    signal,
  }) => {
    // A page well on in the export, so many turns lie between the holds.
    const held = await heldWhenHealthAnswered(
      server,
      {
        start: "hold:read-hydration",
        later: "hold:export-page=30",
        begin: async () => {
          const exporting = fetch(`${server.apiUrl}/export`, {
            headers: { authorization: `Bearer ${server.workingKey}` },
          }).then(async (answer) => ({
            status: answer.status,
            text: await answer.text(),
          }));
          return async () => {
            const exported = await exporting;
            expect(exported.status, exported.text.slice(0, 200)).toBe(200);
            expect(
              exported.text
                .split("\n")
                .filter((line) => line.includes('"item"')).length,
            ).toBeGreaterThanOrEqual(ROWS);
          };
        },
      },
      signal,
    );
    expect(held).toEqual([]);
  }, 600_000);

  it("is answered between two pages of an archive export", async ({
    signal,
  }) => {
    // The last page of the notes, so several pages lie between the holds.
    const held = await heldWhenHealthAnswered(
      server,
      {
        start: "hold:read-hydration",
        later: "hold:export-page=8",
        begin: async () => {
          const exporting = working().exportArchive();
          return async () => {
            expect((await exporting).status).toBe(200);
          };
        },
      },
      signal,
    );
    expect(held).toEqual([]);
  }, 600_000);

  it("is answered between two chunks of a bulk action", async ({ signal }) => {
    // A hundred items a chunk.
    const held = await heldWhenHealthAnswered(
      server,
      {
        start: HOLD.claimed,
        later: `${HOLD.betweenChunks}=38`,
        begin: async () => {
          const id = await queue(working(), {
            action: "update_properties",
            patch: { pass: 4 },
            filter: { tags: [TAG] },
            max_items: ROWS,
          });
          return async () => {
            const done = await working().pollBulkActionToTerminal(id, signal);
            expect(done).toMatchObject({
              status: "completed",
              processed: ROWS,
            });
          };
        },
      },
      signal,
    );
    expect(held).toEqual([]);
  }, 900_000);

  it("is answered between two pages of the blob orphan sweep", async ({
    signal,
  }) => {
    // The sweep reads every item, edge, version and pending patch, two
    // hundred a page, before it purges a blob an earlier run reported.
    const uploaded = await working().uploadBlob(
      randomBytes(64),
      "application/octet-stream",
    );
    expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
    await runJob(server, "blob-orphans", signal);
    const held = await heldWhenHealthAnswered(
      server,
      {
        start: "hold:housekeeping:blob-orphans",
        later: "hold:blob-orphans:purge",
        begin: async () => {
          const sweeping = operatorOf(server).runHousekeeping("blob-orphans");
          return async () => {
            const run = await sweeping;
            expect(run.status, JSON.stringify(run.error)).toBe(200);
            const report = await operatorOf(server).listBlobOrphans();
            expect(report.status, JSON.stringify(report.error)).toBe(200);
            expect(
              report.data.data.some((row) => row.hash === uploaded.data.hash),
              "the sweep purged the orphan",
            ).toBe(false);
          };
        },
      },
      signal,
    );
    expect(held).toEqual([]);
  }, 600_000);

  it("is answered between two pages of version thinning", async ({
    signal,
  }) => {
    // Every note is a candidate its policy keeps whole. The one item the
    // job thins is the last it reaches, by id: created after them, of a
    // type that keeps one version.
    const type = `user.longjobhealth${String(Date.now())}`;
    const registered = await working().registerType({
      id: type,
      fields: { title: { type: "string" } },
      version_policy: { max_versions: 1 },
    } as Parameters<MarfaClient["registerType"]>[0]);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const created = await working().createItem({
      type,
      properties: { title: "v1" },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const last = created.data.item;
    for (let earlier = 0; earlier < 3; earlier++) {
      const updated = await working().updateItem(last.id, {
        properties: { title: `v${String(last.version + 1)}` },
        version: last.version,
      });
      expect(updated.status, JSON.stringify(updated.error)).toBe(200);
      last.version = updated.data.item.version;
    }

    const held = await heldWhenHealthAnswered(
      server,
      {
        start: "hold:housekeeping:version-thinning",
        later: "hold:version-thinning:item",
        begin: async () => {
          const thinning =
            operatorOf(server).runHousekeeping("version-thinning");
          return async () => {
            const run = await thinning;
            expect(run.status, JSON.stringify(run.error)).toBe(200);
            expect(run.data.result).toMatchObject({ pruned: 2 });
          };
        },
      },
      signal,
    );
    expect(held).toEqual([]);
  }, 600_000);
});
