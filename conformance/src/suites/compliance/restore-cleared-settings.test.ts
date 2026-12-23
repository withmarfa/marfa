import { rmSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { editLineFile, itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { HOUR_MS } from "../../utils/moved-clock.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  clientsFor,
  DISK_ONLY,
  everythingClient,
} from "../../utils/own-blob-server.js";
import { tempFolder } from "../../utils/temp-folder.js";

// The fixtures change instance settings and need their own backup folder.
let origin: FreshServer;
let local: MarfaClient;
const backups = tempFolder("marfa-restore-cleared-");

const STRICT = { strict_mode: { types: ["core.task"] } };
const SECRET = "heartbeat_url";
const CHOSEN = {
  trash_retention_days: 45,
  [SECRET]: "https://example.com/beat",
  enforcement: STRICT,
};
const CLEARED = {
  trash_retention_days: null,
  [SECRET]: null,
  enforcement: null,
};

beforeAll(async () => {
  origin = await bootFreshServer("restore-cleared", {
    ...DISK_ONLY,
    MARFA_BACKUP_PATH: backups,
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
  });
  ({ local } = clientsFor(origin));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await origin?.stop();
  rmSync(backups, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

async function configure(body: Record<string, unknown>): Promise<void> {
  const set = await local.patchConfig(body);
  expect(set.status, JSON.stringify(set.error)).toBe(200);
}

async function configured(client: MarfaClient) {
  const read = await client.getConfig();
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const held = read.data as Record<string, unknown>;
  return {
    days: held.trash_retention_days,
    enforcement: held.enforcement,
    secrets: held.secrets_set,
  };
}

const NOTHING_CHOSEN = {
  days: undefined,
  enforcement: undefined,
  secrets: undefined,
};

function settingsMade(created_at?: string): Uint8Array {
  const archive = itemsArchive([], [], [], ({ created_at: _, ...rest }) => ({
    ...rest,
    ...(created_at === undefined ? {} : { created_at }),
  }));
  return editLineFile(archive, "instance", () =>
    [
      { setting: { key: "trash_retention_days", value: 45 } },
      { setting: { key: SECRET, secret: true } },
      { enforcement: STRICT },
    ]
      .map((line) => `${JSON.stringify(line)}\n`)
      .join(""),
  );
}

async function restored(client: MarfaClient, archive: Uint8Array) {
  const answer = await client.restoreArchive(archive);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  await expectMatchesSchema("POST", "/restore", 200, answer.data);
  return answer.data;
}

const LEFT_CLEARED = {
  settings_added: 0,
  settings_stored: [],
  settings_skipped: 1,
  secrets_to_set: [],
  enforcement_added: [],
  enforcement_skipped: ["strict_mode"],
  settings_kept: ["trash_retention_days", SECRET, "strict_mode"],
};
const TAKEN = {
  settings_added: 1,
  settings_stored: ["trash_retention_days"],
  settings_skipped: 0,
  secrets_to_set: [SECRET],
  enforcement_added: ["strict_mode"],
  enforcement_skipped: [],
  settings_kept: [],
};

describe("a restore over settings the instance cleared", () => {
  it(
    "leaves a setting, a secret and an enforcement setting cleared since the backup cleared, where an instance that never had them takes each",
    { timeout: 2 * FRESH_SERVER_TIMEOUT_MS },
    async () => {
      await configure(CHOSEN);
      const ran = await local.runBackup();
      expect(ran.status, JSON.stringify(ran.error)).toBe(200);
      const exported = await (await everythingClient(origin)).exportArchive();
      expect(exported.status).toBe(200);
      await configure(CLEARED);

      const { instance_id, name } = ran.data.backup;
      const own = await local.restoreBackup(instance_id, name);
      expect(own.status, JSON.stringify(own.error)).toBe(200);
      expect(own.data).toMatchObject(LEFT_CLEARED);
      expect(await configured(local)).toEqual(NOTHING_CHOSEN);

      const fresh = await bootFreshServer("restore-cleared-fresh");
      try {
        const other = clientsFor(fresh).local;
        expect(await restored(other, exported.data)).toMatchObject(TAKEN);
        expect(await configured(other)).toMatchObject({
          days: 45,
          enforcement: STRICT,
        });
        for (const [on, { settings_stored, settings_kept }] of [
          [local, LEFT_CLEARED],
          [other, TAKEN],
        ] as const) {
          const audited = await on.listAudit({ action: "restore_archive" });
          expect(audited.status, JSON.stringify(audited.error)).toBe(200);
          expect(audited.data.data[0]!.details).toMatchObject({
            settings_stored,
            settings_kept,
          });
        }
      } finally {
        await fresh.stop();
      }
    },
  );

  it("stores a setting cleared before the archive was made", async () => {
    await configure(CHOSEN);
    await configure(CLEARED);
    const at = (ms: number) => new Date(Date.now() + ms).toISOString();

    // The witness: the same archive, made before the clear, stores none.
    const older = await restored(local, settingsMade(at(-HOUR_MS)));
    expect(older).toMatchObject(LEFT_CLEARED);
    expect(await configured(local)).toEqual(NOTHING_CHOSEN);

    try {
      const newer = await restored(local, settingsMade(at(HOUR_MS)));
      expect(newer).toMatchObject(TAKEN);
      expect(await configured(local)).toMatchObject({
        days: 45,
        enforcement: STRICT,
      });
    } finally {
      await configure(CLEARED);
    }
  });

  it("leaves a cleared setting cleared when the archive does not say when it was made", async () => {
    await configure(CHOSEN);
    await configure(CLEARED);
    for (const created_at of [undefined, "last week"]) {
      const kept = await restored(local, settingsMade(created_at));
      expect(kept, String(created_at)).toMatchObject(LEFT_CLEARED);
      expect(await configured(local)).toEqual(NOTHING_CHOSEN);
    }
  });
});
