import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  HOLD,
  idsWith,
  jobOf,
  queue,
  rowsAndChunk,
  seed,
} from "../../utils/bulk-jobs.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
} from "../../utils/stream.js";

let server: FreshServer;
let learned: { rows: number; chunk: number };
let counter = 0;

beforeAll(async () => {
  const signal = AbortSignal.timeout(2 * FRESH_SERVER_TIMEOUT_MS);

  server = await bootFreshServer("bulk-job-restart");
  learned = await rowsAndChunk(working(), signal);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function working(): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
}

async function announced(head: string): Promise<Map<string, number>> {
  const sentinel = await working().createItem({
    type: "core.note",
    properties: { body: "after the job" },
  });
  expect(sentinel.status).toBe(201);
  const counts = new Map<string, number>();
  await withStream(
    server.apiUrl,
    server.workingKey,
    { lastEventId: head },
    async (stream) => {
      const { events } = await collectUntil(
        stream,
        (frames) =>
          frames.some(
            (frame) =>
              (frame.data as { item?: { id?: string } }).item?.id ===
              sentinel.data.item.id,
          ),
        "the replay to reach the item written after the job",
        AbortSignal.timeout(60_000),
      );
      for (const frame of events) {
        const id = (frame.data as { item?: { id?: string } }).item?.id;
        if (frame.event === "item.updated" && id !== undefined) {
          counts.set(id, (counts.get(id) ?? 0) + 1);
        }
      }
    },
  );
  return counts;
}

describe("a bulk-action job the server was killed on", () => {
  it.for([
    ["before it wrote an item", HOLD.claimed],
    ["with a chunk's items written and not committed", HOLD.inChunk],
    ["between two chunks", HOLD.betweenChunks],
  ])(
    "is finished on the server's return without writing or announcing an item twice, killed %s",
    { timeout: 5 * 60_000 },
    async ([, point], { signal }) => {
      const tag = `killed-${String((counter += 1))}`;
      const rows = learned.rows;
      await seed(working(), tag, rows);
      const head = await baselineEventId(
        server.apiUrl,
        server.workingKey,
        signal,
      );

      await server.setFault(point);
      const id = await queue(working(), {
        action: "update_properties",
        patch: { resumed: tag },
        filter: { tags: [tag] },
      });
      await server.waitForHold(point, signal);
      expect((await jobOf(working(), id)).status).toBe("in_progress");

      await server.restart({ signal: "SIGKILL" });
      const ended = await working().pollBulkActionToTerminal(id, signal);
      expect(ended).toMatchObject({
        status: "completed",
        matched: rows,
        processed: rows,
        succeeded: rows,
        errored: 0,
      });

      const ids = await idsWith(working(), tag);
      expect(ids).toHaveLength(rows);
      let cursor: string | undefined;
      let seen = 0;
      do {
        const page = await working().listItems({
          tags: [tag],
          limit: 200,
          cursor,
        });
        for (const item of page.data.data) {
          expect(item.properties.resumed, item.id).toBe(tag);
          expect(item.version, item.id).toBe(2);
          seen += 1;
        }
        cursor = page.data.next_cursor ?? undefined;
      } while (cursor !== undefined);
      expect(seen).toBe(rows);

      const counts = await announced(head);
      for (const item of ids) expect(counts.get(item), item).toBe(1);
    },
  );
});

it("fails a job whose stored request does not read, ends one that is canceled, and runs the next job", async ({
  signal,
}) => {
  const client = working();
  const tags = ["running", "failed", "canceled", "next"].map(
    (name) => `unread-${name}`,
  );
  for (const tag of tags) await seed(client, tag, 1);
  await server.setFault(HOLD.claimed);
  const ids: string[] = [];
  for (const tag of tags) {
    ids.push(
      await queue(client, {
        action: "update_tags",
        add: [`${tag}-done`],
        filter: { tags: [tag] },
      }),
    );
  }
  const [running, failed, canceled, next] = ids as [
    string,
    string,
    string,
    string,
  ];
  await server.waitForHold(HOLD.claimed, signal);
  withInstanceDatabase(server.sqlitePath, (db) => {
    const store = db.prepare(
      'UPDATE bulk_jobs SET input = \'{"action":"retired"}\' WHERE id = ?',
    );
    store.run(failed);
    store.run(canceled);
  });

  expect((await jobOf(client, failed)).status).toBe("queued");
  const answered = await client.bulkActionCancel(canceled);
  expect(answered.status, JSON.stringify(answered.error)).toBe(200);
  expect(answered.data.status).toBe("canceled");

  await server.clearFault(HOLD.claimed);
  for (const id of [running, next]) {
    const ended = await client.pollBulkActionToTerminal(id, signal);
    expect(ended).toMatchObject({ status: "completed", succeeded: 1 });
  }
  const ended = await jobOf(client, failed);
  expect(ended).toMatchObject({
    status: "failed",
    processed: 0,
    result: { action: "update_tags" },
  });
  expect(ended.error).toMatch(/stored request could not be read/);
  expect((await jobOf(client, canceled)).status).toBe("canceled");
  expect(await idsWith(client, "unread-next-done")).toHaveLength(1);
  expect(await idsWith(client, "unread-failed-done")).toEqual([]);
  expect(await idsWith(client, "unread-canceled-done")).toEqual([]);
});

it("clears a held job when a fixture times out and stops without hanging", async ({
  signal,
}) => {
  const held = await bootFreshServer("bulk-job-timeout");
  try {
    const client = new MarfaClient({
      baseUrl: held.apiUrl,
      apiKey: held.workingKey,
    });
    await seed(client, "timeout", 1);
    await held.setFault(HOLD.inChunk);
    await queue(client, {
      action: "update_tags",
      add: ["done"],
      filter: { tags: ["timeout"] },
    });
    await held.waitForHold(HOLD.inChunk, signal);
    await expect(
      held.waitForHold(HOLD.inChunk, AbortSignal.timeout(1), 2),
    ).rejects.toThrow("1 of 2 did");
    const started = performance.now();
    await held.stop();
    expect(performance.now() - started).toBeLessThan(8_000);
  } finally {
    await held.stop();
  }
}, 180_000);
