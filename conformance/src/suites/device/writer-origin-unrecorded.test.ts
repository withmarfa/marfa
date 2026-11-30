import { DatabaseSync } from "node:sqlite";
import { afterEach, expect, it } from "vitest";
import { BindingDevice } from "../../device/binding-adapter.js";
import { newStore } from "../../device/cli-adapter.js";
import { KEY, requireModule } from "./harness.js";

const EARLIER = "http://earlier.test:8600";
const LATER = "http://later.test:8600";

let device: BindingDevice | undefined;

afterEach(async () => {
  await device?.close();
  device = undefined;
});

function open(store: string, url: string): Promise<BindingDevice> {
  return BindingDevice.start({
    module: requireModule(),
    store,
    url,
    key: KEY,
  });
}

function meta(store: string, key: string): string | undefined {
  const db = new DatabaseSync(store);
  try {
    const row = db.prepare("SELECT value FROM meta WHERE key = ?").get(key) as
      { value: string } | undefined;
    return row?.value;
  } finally {
    db.close();
  }
}

function queueIds(store: string): string[] {
  const db = new DatabaseSync(store);
  try {
    return (
      db.prepare("SELECT id FROM queue ORDER BY queued_seq").all() as {
        id: string;
      }[]
    ).map((row) => row.id);
  } finally {
    db.close();
  }
}

function madeForOrigin(store: string, id: string): string | undefined {
  const db = new DatabaseSync(store);
  try {
    const row = db
      .prepare("SELECT made_for_origin FROM queue WHERE id = ?")
      .get(id) as { made_for_origin: string | null } | undefined;
    return row?.made_for_origin ?? undefined;
  } finally {
    db.close();
  }
}

it("refuses to open as the writer when it cannot record the origin, and accepts no queued write on that open", async () => {
  const store = newStore("writer-origin-unrecorded");
  device = await open(store, EARLIER);
  const kept = await device.createItem({
    type: "core.note",
    properties: { title: "kept", body: "kept" },
  });
  expect(kept.ok, JSON.stringify(kept)).toBe(true);
  if (!kept.ok) return;
  await device.close();
  device = undefined;
  expect(meta(store, "writer_origin")).toBe(EARLIER);
  expect(madeForOrigin(store, kept.value.id)).toBe(EARLIER);

  const db = new DatabaseSync(store);
  try {
    db.exec(
      `CREATE TRIGGER no_writer_origin_insert BEFORE INSERT ON meta
         WHEN NEW.key = 'writer_origin'
         BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;
       CREATE TRIGGER no_writer_origin_update BEFORE UPDATE ON meta
         WHEN NEW.key = 'writer_origin'
         BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;`,
    );
  } finally {
    db.close();
  }

  // A reader does not record the origin, so this open is not the one under test.
  device = await BindingDevice.start({
    module: requireModule(),
    store,
    url: EARLIER,
    key: KEY,
    reader: true,
  });
  const attempt = await device.tryOpen(LATER, KEY);
  expect(attempt.opened, JSON.stringify(attempt.error)).toBe(false);
  await device.close();
  device = undefined;
  expect(meta(store, "writer_origin")).toBe(EARLIER);
  expect(queueIds(store)).toEqual([kept.value.id]);

  const clear = new DatabaseSync(store);
  try {
    clear.exec(
      `DROP TRIGGER no_writer_origin_insert;
       DROP TRIGGER no_writer_origin_update;`,
    );
  } finally {
    clear.close();
  }

  device = await open(store, LATER);
  const queued = await device.createItem({
    type: "core.note",
    properties: { title: "later", body: "later" },
  });
  expect(queued.ok, JSON.stringify(queued)).toBe(true);
  if (!queued.ok) return;
  await device.close();
  device = undefined;
  expect(meta(store, "writer_origin")).toBe(LATER);
  expect(madeForOrigin(store, queued.value.id)).toBe(LATER);
  expect(madeForOrigin(store, kept.value.id)).toBe(EARLIER);
});
