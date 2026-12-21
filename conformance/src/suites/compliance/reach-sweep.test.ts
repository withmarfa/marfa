import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
  writerOf,
} from "../../utils/moved-clock.js";
import { collectUntil, withStream } from "../../utils/stream.js";

// A server of its own: the fixture moves the clock and runs the retention sweep, which purges from the whole instance's bin.

let server: FreshServer;
let writer: MarfaClient;

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);

  server = await bootFreshServer("reach-sweep", QUIET_SCHEDULE);
  writer = writerOf(server);
  await quiet(server, ["trash-purge"], signal);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function reach(): Promise<string> {
  return withStream(
    server.apiUrl,
    server.workingKey,
    {
      query: [
        ["edges", "all"],
        ["copy", "true"],
      ],
    },
    async (stream) => {
      const { events } = await collectUntil(
        stream,
        (frames) => frames.some((frame) => frame.event === "stream_live"),
        "the copy stream's live marker",
        AbortSignal.timeout(15_000),
      );
      const head = events.find((frame) => frame.event === "stream_cursor");
      return (head?.data as { reach: string }).reach;
    },
  );
}

async function answer(
  proof: string,
): Promise<{ status: number; code?: string }> {
  const response = await fetch(`${server.apiUrl}/items?include=metadata`, {
    headers: {
      Authorization: `Bearer ${server.workingKey}`,
      "X-Marfa-Reach": proof,
    },
  });
  const body = (await response.json().catch(() => ({}))) as {
    error?: { code?: string };
  };
  return { status: response.status, code: body.error?.code };
}

async function binned(title: string): Promise<string> {
  const note = await writer.createItem({
    type: "core.note",
    properties: { body: title },
  });
  expect(note.status, JSON.stringify(note.error)).toBe(201);
  expect((await writer.deleteItem(note.data.item.id)).status).toBe(200);
  return note.data.item.id;
}

describe("a purge", () => {
  // retry: 0 because a failed try leaves a binned note that the rerun's sweep would also purge.
  it(
    "keeps the reach across a requested purge and a sweep that purges an item",
    { retry: 0 },
    async ({ signal }) => {
      const config = (await writer.getConfig()).data as Record<string, unknown>;
      const set = await writer.updateConfig({
        ...config,
        trash_retention_days: 1,
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);

      const requested = await binned("a note that is binned and then purged");
      const swept = await binned("a note that is binned and then swept");
      const proof = await reach();
      expect(await answer(proof)).toEqual({ status: 200, code: undefined });

      expect((await writer.purgeItem(requested)).status).toBe(200);
      expect((await writer.getItem(requested)).status).toBe(404);
      expect(await answer(proof)).toEqual({ status: 200, code: undefined });

      await movedClock(server).advance(2 * DAY_MS);
      const sweep = await runJob(server, "trash-purge", signal);
      expect(sweep.outcome).toBe("succeeded");
      expect(sweep.result).toMatchObject({ deleted: 1 });
      expect((await writer.getItem(swept)).status).toBe(404);
      expect(await answer(proof)).toEqual({ status: 200, code: undefined });
      expect(await reach()).toBe(proof);

      // The witness: a write that changes the reach refuses the same proof.
      const retyped = await writer.createItem({
        type: "core.note",
        properties: { title: "moved", body: "a note moved to another type" },
      });
      expect(retyped.status, JSON.stringify(retyped.error)).toBe(201);
      const moved = await writer.updateItem(retyped.data.item.id, {
        type: "core.task",
        retype: true,
        version: retyped.data.item.version,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      expect(await answer(proof)).toEqual({
        status: 409,
        code: "reach_changed",
      });
    },
  );
});
