import { afterAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { localFetch } from "../../utils/control-request.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("an item an archive restores to the bin", () => {
  it(
    "keeps an item an archive restored to the bin for the whole retention after the restore, where one trashed as long ago is purged",
    async ({ signal }) => {
      const server = await bootFreshServer("restore-bin", QUIET_SCHEDULE);
      await quiet(server, ["trash-purge"], signal);
      const { working, local } = clientsFor(server);
      const clock = movedClock(server);
      const set = await local.patchConfig({ trash_retention_days: 7 });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
      const binned = async (title: string): Promise<string> => {
        const made = await working.createItem({
          type: "core.note",
          properties: { title },
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        const { id } = made.data.item;
        expect((await working.deleteItem(id)).status).toBe(200);
        return id;
      };
      const read = async (id: string) => {
        const got = await working.getItem(id, "any");
        expect([200, 404], JSON.stringify(got.error)).toContain(got.status);
        return got.status === 404 ? undefined : got.data.item;
      };

      const wanted = await binned("wanted");
      const before = (await read(wanted))!;
      const archive = await (
        await everythingClient(server)
      ).exportArchive({ state: "any" });
      expect(archive.status).toBe(200);

      // The witness: at this age, an item no restore brought back is purged.
      await clock.advance(8 * DAY_MS);
      expect((await runJob(server, "trash-purge", signal)).result).toEqual({
        deleted: 1,
      });
      expect(await read(wanted)).toBeUndefined();

      const from = clock.now();
      const restored = await local.restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.imported).toBe(1);
      const to = clock.now();
      expect((await read(wanted))!.trashed_at).toBe(before.trashed_at);

      const listed = await localFetch(
        server.controlSocket,
        `${server.apiUrl}/trash`,
      );
      expect(listed.status).toBe(200);
      const { data } = (await listed.json()) as {
        data: { id: string; eligible_for_deletion_at: string }[];
      };
      const eligible = Date.parse(
        data.find((row) => row.id === wanted)!.eligible_for_deletion_at,
      );
      expect(eligible).toBeGreaterThanOrEqual(from + 7 * DAY_MS - 1000);
      expect(eligible).toBeLessThanOrEqual(to + 7 * DAY_MS + 1000);

      await clock.advance(6 * DAY_MS);
      expect((await runJob(server, "trash-purge", signal)).result).toEqual({
        deleted: 0,
      });
      expect(await read(wanted)).toBeDefined();
      await clock.advance(2 * DAY_MS);
      expect((await runJob(server, "trash-purge", signal)).result).toEqual({
        deleted: 1,
      });
      expect(await read(wanted)).toBeUndefined();
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});
