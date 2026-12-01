import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { describe, expect, it } from "vitest";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import { requireBinary } from "./harness.js";

/**
 * A device upgrading a store an earlier release made (the device chapter,
 * `device/schema-upgrade` and `device/schema-upgrade-keeps-queue`).
 *
 * Each `fixtures/store-v*.sql` is a text dump of a store a published release
 * wrote with its own server and command line, frozen in the repository; its
 * header says how it was made. 0.0.89 wrote the first store version a build
 * upgrades, and the others the versions between that one and the next. No
 * command can make an earlier release's store, so each test loads a dump into
 * a store of its own.
 */

const RELEASES: ReadonlyArray<readonly [release: string, version: number]> = [
  ["0.0.89", 11],
  ["0.0.113", 12],
  ["0.0.119", 13],
];

/** The columns of a queued write that an upgrade has to keep. */
const KEPT =
  "SELECT id, idempotency_key, kind, item_id, payload AS body, base_version, verdict, reason FROM queue ORDER BY seq";

function load(release: string): CliDevice {
  const store = newStore(`store-upgrade-${release}`);
  const db = new DatabaseSync(store, {
    defensive: false,
    enableForeignKeyConstraints: false,
  });
  try {
    db.exec(
      readFileSync(
        join(import.meta.dirname, "fixtures", `store-v${release}.sql`),
        "utf8",
      ),
    );
    db.exec("PRAGMA journal_mode = WAL");
  } finally {
    db.close();
  }
  return new CliDevice({ binary: requireBinary(), store });
}

function read(store: string, sql: string): Record<string, unknown>[] {
  const db = new DatabaseSync(store, { readOnly: true });
  try {
    return db.prepare(sql).all() as Record<string, unknown>[];
  } finally {
    db.close();
  }
}

function versionOf(store: string): number {
  return Number(read(store, "PRAGMA user_version")[0]!.user_version);
}

function storeId(store: string): unknown {
  return read(store, "SELECT value FROM meta WHERE key = 'store_id'")[0]?.value;
}

/** The version this build makes a store at, read from one it makes here. */
async function versionThisBuildMakes(): Promise<number> {
  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore("store-upgrade-made-here"),
  });
  const made = await device.status();
  expect(made.ok, JSON.stringify(made)).toBe(true);
  return versionOf(device.store);
}

describe("a store an earlier release made", () => {
  it.each(RELEASES)(
    "upgrades in place the store release %s wrote, before it reads it",
    async (release, version) => {
      const device = load(release);
      const current = await versionThisBuildMakes();
      expect(versionOf(device.store)).toBe(version);
      expect(version).toBeLessThan(current);
      const madeAs = storeId(device.store);
      expect(madeAs).toEqual(expect.any(String));

      // A reader does not upgrade, and refuses what it would have to read as
      // it stands.
      const reading = await device.reopen({ reader: true }).queue();
      expect(reading.ok ? reading.value : reading.refusal.code).toBe(
        "wrong_schema",
      );
      expect(versionOf(device.store)).toBe(version);

      // The writer's first read answers, so the store was upgraded before it.
      const queued = await device.queue();
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      expect(versionOf(device.store)).toBe(current);

      expect(storeId(device.store), "another store took its place").toBe(
        madeAs,
      );
      expect(
        readdirSync(dirname(device.store)).filter((name) =>
          name.includes(".refused"),
        ),
      ).toEqual([]);
      const after = await device.reopen({ reader: true }).queue();
      expect(after.ok, JSON.stringify(after)).toBe(true);
    },
  );

  it.each(RELEASES)(
    "keeps every write the store release %s wrote holds, as it held it",
    async (release, version) => {
      const device = load(release);
      const held = read(device.store, KEPT);
      expect(held.map((write) => write.verdict)).toEqual([
        "accepted",
        "merged",
        "refused",
        "blocked",
        null,
        null,
        null,
        null,
        null,
        null,
      ]);
      expect(versionOf(device.store)).toBe(version);

      const queued = await device.queue();
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      if (!queued.ok) return;
      expect(versionOf(device.store)).toBeGreaterThan(version);

      expect(read(device.store, KEPT)).toEqual(held);
      expect(
        queued.value.map((write) => ({
          id: write.id,
          idempotency_key: write.idempotency_key,
          kind: write.kind,
          item_id: write.item_id,
          body: write.body,
          base_version: write.base_version,
          verdict: write.verdict,
          reason: write.reason,
        })),
      ).toEqual(
        held.map((write) => ({
          ...write,
          body: JSON.parse(String(write.body)) as unknown,
        })),
      );
    },
  );
});
