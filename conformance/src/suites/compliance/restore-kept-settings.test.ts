import { afterAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { editLineFile, itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { clientsFor } from "../../utils/own-blob-server.js";

afterAll(stopFreshServers, 3 * FRESH_SERVER_TIMEOUT_MS);

const withSettings = (settings: Record<string, unknown>) =>
  editLineFile(itemsArchive([]), "instance", () =>
    Object.entries(settings)
      .map(([key, value]) => `${JSON.stringify({ setting: { key, value } })}\n`)
      .join(""),
  );

async function restored(client: MarfaClient, archive: Uint8Array) {
  const answer = await client.restoreArchive(archive);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  await expectMatchesSchema("POST", "/restore", 200, answer.data);
  return answer.data;
}

async function configured(client: MarfaClient) {
  const read = await client.getConfig();
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data as unknown as Record<string, unknown>;
}

// A server of its own for each run: an instance takes an archive's settings once.
async function instanceHoldingANote(name: string): Promise<MarfaClient> {
  const { working, local } = clientsFor(await bootFreshServer(name));
  const made = await working.createItem({
    type: "core.note",
    properties: { title: "here already" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return local;
}

describe("a restore over what an instance keeps", () => {
  it(
    "stores no period shorter than the one an instance that holds items keeps, and names it, where an instance that holds none takes it",
    async () => {
      const archive = withSettings({
        trash_retention_days: 45,
        version_max_versions: 100,
        audit_retention_days: 0,
      });
      const holding = await instanceHoldingANote("restore-kept-holding");
      const partly = await restored(holding, archive);
      expect(partly.settings_stored).toEqual(["audit_retention_days"]);
      expect(partly.settings_kept).toEqual([
        "trash_retention_days",
        "version_max_versions",
      ]);
      const after = await configured(holding);
      expect(after.trash_retention_days).toBeUndefined();
      expect(after.version_max_versions).toBeUndefined();
      expect(after.audit_retention_days).toBe(0);

      const empty = clientsFor(
        await bootFreshServer("restore-kept-empty"),
      ).local;
      const whole = await restored(empty, archive);
      expect(whole.settings_added).toBe(3);
      expect(whole.settings_kept).toEqual([]);
      expect(await configured(empty)).toMatchObject({
        trash_retention_days: 45,
        version_max_versions: 100,
        audit_retention_days: 0,
      });
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "leaves out the version windows that cannot be used with one the instance holds, names them, and restores the rest",
    async () => {
      const holding = await instanceHoldingANote("restore-kept-windows");
      const set = await holding.patchConfig({
        version_weekly_snapshot_days: 300,
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
      const answer = await restored(
        holding,
        withSettings({
          version_recent_days: 100,
          version_daily_snapshot_days: 400,
          version_weekly_snapshot_days: 500,
          audit_retention_days: 0,
        }),
      );
      expect(answer.settings_stored).toEqual(["audit_retention_days"]);
      expect(answer.settings_kept).toEqual([
        "version_recent_days",
        "version_daily_snapshot_days",
        "version_weekly_snapshot_days",
      ]);
      const after = await configured(holding);
      expect(after.version_recent_days).toBeUndefined();
      expect(after.version_daily_snapshot_days).toBeUndefined();
      expect(after.version_weekly_snapshot_days).toBe(300);
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
