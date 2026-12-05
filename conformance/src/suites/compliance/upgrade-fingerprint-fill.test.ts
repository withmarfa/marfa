import { join } from "node:path";
import type { DatabaseSync } from "node:sqlite";
import { afterAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaVersion } from "../../client/types.js";
import {
  FRESH_SERVER_TIMEOUT_MS,
  keepStatusLog,
} from "../../utils/fresh-server.js";
import { FINGERPRINT_FORM, itemFingerprint } from "../../utils/fingerprint.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { stopServerAtCleanup } from "../../utils/refused-boot.js";
import {
  ITEM_IDS,
  KEY_SALT,
  loadDump,
  WORKING_KEY,
} from "../../utils/release-dump.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { QUIET_TUNING } from "../../utils/tuning.js";
import { pollUntil } from "../../utils/wait.js";
import {
  bootUnclaimedServer,
  stopServer,
} from "../../../scripts/marfa-server.js";

// No operation can make a database written before the server kept fingerprints, so the v0.0.90 dump is loaded with many snapshots added to one item, and the fill's progress is read from the file between two starts.

const SNAPSHOTS = 1000;
const ITEM = ITEM_IDS[0];
// Five versions a page and a pause between pages hold the fill open for many seconds, so the first request comes while it runs.
const SLOW = [
  ...QUIET_TUNING,
  "fingerprint_fill_batch=5",
  "fingerprint_fill_pause_ms=100",
];

const states: string[] = [];

afterAll(async () => {
  for (const state of states.splice(0)) await stopServer({ state });
}, FRESH_SERVER_TIMEOUT_MS);

function withSnapshots(db: DatabaseSync): void {
  const item = db
    .prepare(
      "SELECT seq, type, tier, occurred_at, source_id FROM items WHERE id = ?",
    )
    .get(ITEM) as {
    seq: number;
    type: string;
    tier: string;
    occurred_at: string;
    source_id: string | null;
  };
  const insert = db.prepare(
    "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, occurred_at, source_id, created_at) VALUES (?, ?, ?, jsonb(?), ?, ?, ?, ?, ?)",
  );
  db.exec("BEGIN");
  for (let version = 1; version <= SNAPSHOTS; version += 1) {
    insert.run(
      item.seq,
      version,
      `01f00000-0000-7000-8000-1${version.toString(16).padStart(11, "0")}`,
      JSON.stringify({ body: `draft ${String(version)}`, stars: version }),
      item.type,
      item.tier,
      item.occurred_at,
      item.source_id,
      item.occurred_at,
    );
  }
  db.prepare("UPDATE items SET version = ? WHERE seq = ?").run(
    SNAPSHOTS + 1,
    item.seq,
  );
  db.exec("COMMIT");
}

async function boot(
  state: string,
  tuning: readonly string[] = QUIET_TUNING,
): Promise<MarfaClient> {
  const { url } = await bootUnclaimedServer({
    state,
    env: { MARFA_KEY_SALT: KEY_SALT, MARFA_TEST_TUNING: tuning.join(",") },
  });
  stopServerAtCleanup(state);
  return new MarfaClient({ baseUrl: url, apiKey: WORKING_KEY });
}

async function stop(state: string): Promise<void> {
  keepStatusLog(state);
  await stopServer({ state });
}

function upgraded(): string {
  const state = tempFolder("marfa-fingerprint-fill-");
  loadDump(join(state, "marfa.db"), withSnapshots);
  states.push(state);
  return state;
}

async function history(client: MarfaClient): Promise<MarfaVersion[]> {
  const all: MarfaVersion[] = [];
  let cursor: string | undefined;
  do {
    const page = await client.getVersions(ITEM, { limit: 100, cursor });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    all.push(...page.data.data);
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return all;
}

async function filled(
  client: MarfaClient,
  signal: AbortSignal,
): Promise<string> {
  // Items are filled after their snapshots, so the item's fingerprint marks the end of the fill.
  return pollUntil(
    "the fill to give the item its fingerprint",
    async () => (await client.getItem(ITEM)).data.item.fingerprint ?? undefined,
    signal,
  );
}

describe("filling the fingerprints of versions written before the upgrade", () => {
  it(
    "answers requests while it fills, answers null for a version not yet filled, resumes after a restart, and fills as a second server on a copy fills",
    async ({ signal }) => {
      const state = upgraded();
      let client = await boot(state, SLOW);

      const first = await client.getItem(ITEM);
      expect(first.status, JSON.stringify(first.error)).toBe(200);
      expect(first.data.item.version).toBe(SNAPSHOTS + 1);
      expect(first.data.item.fingerprint).toBeNull();
      await pollUntil(
        "the fill to reach the first snapshot",
        async () =>
          (await client.getVersions(ITEM, { limit: 1 })).data.data[0]
            ?.fingerprint ?? undefined,
        signal,
      );
      // The witness: the item is still unfilled once the fill has started, so the null above was a version not yet filled.
      expect((await client.getItem(ITEM)).data.item.fingerprint).toBeNull();
      await stop(state);

      const progress = withInstanceDatabase(join(state, "marfa.db"), (db) => ({
        walked: db
          .prepare(
            "SELECT after_seq FROM fingerprint_fill WHERE kind = 'item_versions'",
          )
          .get()?.after_seq,
        left: Number(
          db
            .prepare(
              "SELECT count(*) AS n FROM item_versions WHERE fingerprint IS NULL",
            )
            .get()?.n,
        ),
      }));
      expect(Number(progress.walked)).toBeGreaterThan(0);
      expect(progress.left).toBeGreaterThan(0);
      expect(progress.left).toBeLessThan(SNAPSHOTS);

      client = await boot(state);
      const print = await filled(client, signal);
      const item = (await client.getItem(ITEM)).data.item;
      expect(print).toMatch(FINGERPRINT_FORM);
      expect(print).toBe(itemFingerprint(item));
      const snapshots = await history(client);
      expect(snapshots).toHaveLength(SNAPSHOTS);
      for (const snapshot of snapshots) {
        expect(snapshot.fingerprint, String(snapshot.version)).toBe(
          itemFingerprint(snapshot),
        );
      }
      const others = await Promise.all(
        ITEM_IDS.slice(1).map(
          async (id) => (await client.getItem(id)).data.item,
        ),
      );
      for (const other of others) {
        expect(other.fingerprint).toBe(itemFingerprint(other));
      }
      await stop(state);

      const copy = upgraded();
      const second = await boot(copy);
      expect(await filled(second, signal)).toBe(print);
      expect((await history(second)).map((v) => v.fingerprint)).toEqual(
        snapshots.map((v) => v.fingerprint),
      );
      for (const other of others) {
        expect((await second.getItem(other.id)).data.item.fingerprint).toBe(
          other.fingerprint,
        );
      }
      await stop(copy);
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});
