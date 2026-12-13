import { DatabaseSync } from "node:sqlite";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import type { CliDevice } from "../../device/cli-adapter.js";
import {
  asStoreBeforeFingerprints,
  lastEventPrint,
  withoutLastEventFingerprint,
} from "./harness.js";
import {
  ageLogPast,
  expired,
  keptBlocked,
  named,
  note,
  parentOf,
  put,
  readOnlyNote,
  readOnlyWriter,
  rowWritesTo,
  queue,
  sent,
  type World,
  serverRows,
  steps,
  TIMEOUT,
  title,
  value,
  world,
  writesTo,
} from "./server-restored.shared.js";

/** Leaves the store as schema 18 held it, as the build that upgrades it does, and fills it in place as that upgrade owes. */
async function upgraded(
  device: CliDevice,
  types = ["core.note"],
): Promise<void> {
  asStoreBeforeFingerprints(device.store);
  value(await device.hydrate(types, "library"));
}

interface Receipt {
  write_id: string;
  subject: string;
  id: string;
  version: number | null;
  removal: number;
  fingerprint: string | null;
  kind: string | null;
  body: string | null;
  base: string | null;
  base_version: number | null;
  base_fingerprint: string | null;
}

interface RowReceipt {
  item_id: string;
  id: string;
  removal: number;
  fingerprint: string | null;
}

/** Reads the device's own store, which no command prints: the answers it keeps of its writes, oldest first. */
function receipts(device: CliDevice): Receipt[] {
  const db = new DatabaseSync(device.store, { readOnly: true });
  try {
    return db
      .prepare(
        `SELECT write_id, subject, id, version, removal, fingerprint, kind, body, base, base_version, base_fingerprint
           FROM answer_receipts ORDER BY write_id`,
      )
      .all() as unknown as Receipt[];
  } finally {
    db.close();
  }
}

function rowReceipts(device: CliDevice): RowReceipt[] {
  const db = new DatabaseSync(device.store, { readOnly: true });
  try {
    return db
      .prepare(
        `SELECT item_id, id, removal, fingerprint FROM row_receipts ORDER BY write_id, ord`,
      )
      .all() as unknown as RowReceipt[];
  } finally {
    db.close();
  }
}

describe("a write names and keeps the fingerprint of the version it was made from", () => {
  it(
    "names the fingerprint of the version the copy holds beside the base of an item edit and an edge update",
    async () => {
      const w = await world("fp-names");
      const a = await note(w.client(), "first");
      const b = await note(w.client(), "second");
      const edge = await w.client().createEdge({
        from_id: a.id,
        to_id: b.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      value(await w.device.catchUp());

      const held = await w.client().getItem(a.id);
      expect(held.ok && held.data.item.fingerprint).toMatch(/^1:/);
      value(
        await w.device.update(a.id, {
          properties: { title: "edited" },
          version: a.version,
        }),
      );
      value(
        await w.device.updateEdge(edge.data.edge.id, {
          properties: { weight: 2 },
          version: edge.data.edge.version,
        }),
      );
      w.writes.splice(0);
      value(await w.device.drain());

      const [itemEdit] = writesTo(w, `PATCH /items/${a.id}`);
      expect(itemEdit?.body).toMatchObject({
        version: a.version,
        fingerprint: held.ok ? held.data.item.fingerprint : null,
      });
      const [edgeEdit] = writesTo(w, `PATCH /edges/${edge.data.edge.id}`);
      expect(edgeEdit?.body.version ?? edgeEdit?.query.get("version")).toBe(
        edge.data.edge.version,
      );
      expect(JSON.stringify(edgeEdit)).toContain(
        String(edge.data.edge.fingerprint),
      );
    },
    TIMEOUT,
  );

  it(
    "names no fingerprint beside a version the caller says it read and the copy skipped",
    async () => {
      const w = await world("fp-skipped");
      const c = await note(w.client(), "third");
      value(await w.device.catchUp());
      for (const [name, text] of [
        ["body", "one"],
        ["summary", "two"],
      ] as const) {
        const moved = await w.client().updateItem(c.id, {
          properties: { [name]: text },
          version: (await w.client().getItem(c.id)).data.item.version,
        });
        expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      }
      value(await w.device.catchUp());
      expect(value(await w.device.get(c.id)).version).toBe(c.version + 2);
      value(
        await w.device.update(c.id, {
          properties: { title: "read earlier" },
          version: c.version + 1,
          asRead: true,
        }),
      );
      w.writes.splice(0);
      value(await w.device.drain());
      const [asRead] = writesTo(w, `PATCH /items/${c.id}`);
      expect(asRead?.body.version).toBe(c.version + 1);
      expect(asRead?.body.fingerprint).toBeUndefined();
      const [kept] = receipts(w.device);
      expect(kept).toMatchObject({ base: "unproven", base_fingerprint: null });
    },
    TIMEOUT,
  );

  it(
    "keeps the write, its base and the version and fingerprint its answer gave, for an item edit, an edge update and a row write",
    async () => {
      const w = await world("fp-receipt");
      const a = await note(w.client(), "first");
      const b = await note(w.client(), "second");
      const edge = await w.client().createEdge({
        from_id: a.id,
        to_id: b.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      const row = uuidv7();
      const table = await steps(w.client(), "fpreceipt", [[put(row, 1)]]);
      const holder = table.items[0] ?? "";
      value(await w.device.hydrate(["core.note", table.type], "library"));
      value(await w.device.holdTable(table.type, "steps"));
      value(await w.device.catchUp());
      const before = await w.client().getItem(a.id);
      const beforeEdge = edge.data.edge;

      value(
        await w.device.update(a.id, {
          properties: { title: "edited" },
          version: a.version,
        }),
      );
      value(
        await w.device.updateEdge(beforeEdge.id, {
          properties: { weight: 2 },
          version: beforeEdge.version,
        }),
      );
      value(
        await w.device.writeRows(holder, "steps", [
          { op: "patch", id: row, values: { count: 2 } },
        ]),
      );
      w.writes.splice(0);
      value(await w.device.drain());

      const after = await w.client().getItem(a.id);
      const afterEdge = await w.client().getEdge(beforeEdge.id);
      const [itemReceipt, edgeReceipt] = receipts(w.device);
      expect(itemReceipt).toMatchObject({
        subject: "item",
        id: a.id,
        kind: "update_item",
        base: "proven",
        base_version: a.version,
        base_fingerprint: before.ok ? before.data.item.fingerprint : null,
        version: after.ok ? after.data.item.version : null,
        fingerprint: after.ok ? after.data.item.fingerprint : null,
      });
      expect(JSON.parse(itemReceipt?.body ?? "{}")).toEqual(
        writesTo(w, `PATCH /items/${a.id}`)[0]?.body,
      );
      expect(edgeReceipt).toMatchObject({
        subject: "edge",
        id: beforeEdge.id,
        kind: "update_edge",
        base: "proven",
        base_version: beforeEdge.version,
        base_fingerprint: beforeEdge.fingerprint,
        version: afterEdge.ok ? afterEdge.data.edge.version : null,
        fingerprint: afterEdge.ok ? afterEdge.data.edge.fingerprint : null,
      });
      expect(JSON.parse(edgeReceipt?.body ?? "{}")).toEqual(
        writesTo(w, `PATCH /edges/${beforeEdge.id}`)[0]?.body,
      );
      expect(rowReceipts(w.device)).toMatchObject([
        {
          item_id: holder,
          id: row,
          removal: 0,
          fingerprint: (await serverRows(w.client(), holder))[row]?.fingerprint,
        },
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps as the base of a write behind an earlier write of its own the version and fingerprint the answer to the earlier one gave",
    async () => {
      const w = await world("fp-dependent");
      const a = await note(w.client(), "first");
      const b = await note(w.client(), "second");
      const edge = await w.client().createEdge({
        from_id: a.id,
        to_id: b.id,
        edge_type: "references",
        properties: { weight: 1, label: "one" },
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      const edgeId = edge.data.edge.id;
      value(await w.device.catchUp());
      for (const [field, text] of [
        ["title", "second"],
        ["body", "third"],
      ] as const)
        value(
          await w.device.update(a.id, {
            properties: { [field]: text },
            version: a.version,
          }),
        );
      for (const [field, text] of [
        ["weight", 2],
        ["label", "two"],
      ] as const)
        value(
          await w.device.updateEdge(edgeId, {
            properties: { [field]: text },
            version: edge.data.edge.version,
          }),
        );
      value(await w.device.drain());

      const [first, second, firstEdge, secondEdge] = receipts(w.device);
      expect(first?.base).toBe("proven");
      expect(second).toMatchObject({
        base: "proven",
        base_version: first?.version,
        base_fingerprint: first?.fingerprint,
      });
      expect(second?.base_version).toBe(a.version + 1);
      expect(firstEdge?.base).toBe("proven");
      expect(secondEdge).toMatchObject({
        base: "proven",
        base_version: firstEdge?.version,
        base_fingerprint: firstEdge?.fingerprint,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the fingerprint of the content an answer with no fingerprint gives as the base of the write behind it",
    async () => {
      const w = await world("fp-no-print");
      const a = await note(w.client(), "first");
      value(await w.device.catchUp());
      // An answer the server kept from before it kept fingerprints is replayed without one.
      let stripped = 0;
      w.rewriteAnswers((method, path, body) => {
        if (method !== "PATCH" || path !== `/items/${a.id}`) return undefined;
        const answer = body as { item: Record<string, unknown> };
        const { fingerprint: _removed, ...item } = answer.item;
        stripped += 1;
        return { ...answer, item };
      });
      for (const [field, text] of [
        ["title", "second"],
        ["body", "third"],
      ] as const)
        value(
          await w.device.update(a.id, {
            properties: { [field]: text },
            version: a.version,
          }),
        );
      value(await w.device.drain());
      expect(stripped).toBe(2);

      const history = await w.client().getVersions(a.id, { limit: 100 });
      expect(history.ok, JSON.stringify(history.error)).toBe(true);
      const printAt = (version: number | null | undefined) =>
        history.ok
          ? history.data.data.find((entry) => entry.version === version)
              ?.fingerprint
          : undefined;
      const [first, second] = receipts(w.device);
      expect(first?.version).toBe(a.version + 1);
      expect(printAt(first?.version)).toMatch(/^1:/);
      expect(first?.fingerprint).toBe(printAt(first?.version));
      expect(second).toMatchObject({
        base: "proven",
        base_version: first?.version,
        base_fingerprint: printAt(first?.version),
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the base of a write that creates an item or an edge as absent",
    async () => {
      const w = await world("fp-create");
      const a = await note(w.client(), "first");
      const table = await steps(w.client(), "fpcreate", [[put(uuidv7(), 1)]]);
      const holder = table.items[0] ?? "";
      value(await w.device.hydrate(["core.note", table.type], "library"));
      value(await w.device.holdTable(table.type, "steps"));
      value(await w.device.catchUp());
      const made = value(
        await w.device.create({
          type: "core.note",
          properties: { title: "made here" },
        }),
      );
      value(
        await w.device.createEdge({
          source: a.id,
          target: made.item_id ?? "",
          type: "references",
        }),
      );
      value(await w.device.writeRows(holder, "steps", [put(uuidv7(), 5)]));
      value(await w.device.drain());

      const [item, edge] = receipts(w.device);
      expect(item).toMatchObject({
        subject: "item",
        kind: "create_item",
        base: "absent",
        base_version: null,
        base_fingerprint: null,
      });
      expect(edge).toMatchObject({
        subject: "edge",
        kind: "create_edge",
        base: "absent",
        base_version: null,
        base_fingerprint: null,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the outcome of a delete of an item or an edge as absent",
    async () => {
      const w = await world("fp-delete");
      const a = await note(w.client(), "first");
      const b = await note(w.client(), "second");
      const edge = await w.client().createEdge({
        from_id: a.id,
        to_id: b.id,
        edge_type: "references",
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      value(await w.device.catchUp());
      value(await w.device.deleteEdge(edge.data.edge.id));
      value(await w.device.deleteItem(b.id));
      value(await w.device.drain());

      const [edgeDelete, itemDelete] = receipts(w.device);
      expect(edgeDelete).toMatchObject({
        subject: "edge",
        id: edge.data.edge.id,
        kind: "delete_edge",
        removal: 1,
        fingerprint: null,
      });
      expect(itemDelete).toMatchObject({
        subject: "item",
        id: b.id,
        kind: "delete_item",
        removal: 1,
        fingerprint: null,
      });
    },
    TIMEOUT,
  );
});

interface Lost {
  w: World;
  id: string;
  held: { id: string; version: number };
  /** The fingerprint of the version the lost writes were made from. */
  base: string;
  image: string;
}

/** The server's fingerprint of an item as it now stands. */
async function printOf(w: World, id: string): Promise<string> {
  const read = await w.client().getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item.fingerprint as string;
}

/** An item the device edits after a backup, each edit queued behind the one before and answered. */
async function lostEdit(
  label: string,
  edits: Record<string, unknown>[] = [{ title: "after the backup" }],
): Promise<Lost> {
  const w = await world(label);
  const held = await note(w.client(), "before the backup");
  value(await w.device.catchUp());
  const base = await printOf(w, held.id);
  const image = await w.original.image();
  for (const properties of edits)
    value(
      await w.device.update(held.id, { properties, version: held.version }),
    );
  expect((await sent(w.device)).answered).toBe(edits.length);
  return { w, id: held.id, held, base, image };
}

/** Restores the backup, compares the copy with the restored server and leaves each lost write blocked. */
async function restored(lost: Lost): Promise<void> {
  await lost.w.restore(lost.image);
  expect(expired(await lost.w.device.catchUp())).toBe("copy_expired");
  value(await lost.w.device.hydrate(["core.note"], "library"));
}

async function released(w: World): Promise<void> {
  value(await w.device.release({ reason: "server_restored" }));
  value(await w.device.drain());
}

async function blocked(w: World): Promise<string[]> {
  return (await queue(w.device))
    .filter((write) => write.verdict === "blocked")
    .map((write) => `${write.kind} ${write.reason ?? ""}`);
}

async function itemOn(w: World, id: string): Promise<Record<string, unknown>> {
  const read = await w.client().getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item.properties as Record<string, unknown>;
}

describe("a write a restored server lost is put back by the content it was made from", () => {
  it(
    "sends one exact edit of the copy's content naming the server's current version and fingerprint, for writes that follow one another",
    async () => {
      const lost = await lostEdit("fp-exact", [
        { title: "first after" },
        { body: "second after" },
      ]);
      const { w, id } = lost;
      await restored(lost);
      expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);
      w.writes.splice(0);
      await released(w);

      const edits = writesTo(w, `PATCH /items/${id}`);
      expect(edits, "one edit puts back every write of the chain").toHaveLength(
        1,
      );
      expect(edits[0]?.body).toMatchObject({
        properties: { title: "first after", body: "second after" },
        properties_mode: "replace",
        version_match: "exact",
        version: lost.held.version,
        fingerprint: lost.base,
      });
      expect(await itemOn(w, id)).toMatchObject({
        title: "first after",
        body: "second after",
      });
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "withdraws the writes and sends nothing where the server's item holds the copy's content at another version",
    async () => {
      const lost = await lostEdit("fp-same");
      const { w, id } = lost;
      await restored(lost);
      // Another writer's text at the version the copy's edit made, then the copy's text a version later.
      for (const title of ["theirs", "after the backup"]) {
        const now = await w.client().getItem(id);
        const wrote = await w.client().updateItem(id, {
          properties: { title },
          version: now.data.item.version,
        });
        expect(wrote.ok, JSON.stringify(wrote.error)).toBe(true);
      }
      await w.device.hydrate(["core.note"], "library");
      value(await w.device.hydrate(["core.note"], "library"));
      w.writes.splice(0);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());

      expect(writesTo(w, `PATCH /items/${id}`)).toEqual([]);
      expect(writesTo(w, "POST /items")).toEqual([]);
      expect(await blocked(w)).toEqual([]);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "after the backup",
      );
      expect(
        value(await w.device.get(id)).version,
        "the copy took the server's item",
      ).toBe(lost.held.version + 2);
    },
    TIMEOUT,
  );

  it.each(["version_conflict", "ancestor_unavailable"])(
    "keeps the copy's content as a conflicted copy, sending nothing more for the writes, where the server answers the exact edit %s",
    async (code) => {
      const lost = await lostEdit(`fp-collision-${code}`);
      const { w, id } = lost;
      await restored(lost);
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${id}`
          ? {
              status: 409,
              body: { error: { code, message: "the item changed" } },
            }
          : undefined,
      );
      w.writes.splice(0);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());

      expect(
        writesTo(w, `PATCH /items/${id}`),
        "an edit is tried once",
      ).toHaveLength(1);
      const [copy] = writesTo(w, "POST /items");
      expect(copy?.body).toMatchObject({
        conflicted_copy_of: id,
        properties: { title: "after the backup" },
      });
      expect(await blocked(w)).toEqual([]);
      expect(await itemOn(w, id)).toMatchObject({ title: "before the backup" });
    },
    TIMEOUT,
  );

  it(
    "keeps the writes blocked where the server refuses the exact edit for a reason a later send cannot clear",
    async () => {
      const lost = await lostEdit("fp-refused");
      const { w, id } = lost;
      await restored(lost);
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${id}`
          ? {
              status: 400,
              body: {
                error: { code: "invalid_properties", message: "no" },
              },
            }
          : undefined,
      );
      w.writes.splice(0);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());

      expect(writesTo(w, `PATCH /items/${id}`)).toHaveLength(1);
      expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);

      // A release again keeps the copy's content beside the server's item.
      w.answerInstead(() => undefined);
      w.writes.splice(0);
      await released(w);
      await released(w);
      expect(writesTo(w, `PATCH /items/${id}`)).toEqual([]);
      expect(writesTo(w, "POST /items")[0]?.body).toMatchObject({
        conflicted_copy_of: id,
      });
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps the copy's content as a conflicted copy where nothing the server holds is the version the earliest lost write was made from",
    async () => {
      const lost = await baseLost("fp-copy-base");
      const { w, id } = lost;
      w.writes.splice(0);
      await released(w);
      await released(w);

      expect(writesTo(w, `PATCH /items/${id}`)).toEqual([]);
      const [copy] = writesTo(w, "POST /items");
      expect(copy?.body).toMatchObject({
        conflicted_copy_of: id,
        properties: { title: "mine on theirs" },
      });
      expect(await blocked(w)).toEqual([]);
      expect(await itemOn(w, id)).toMatchObject({ title: "before the backup" });
    },
    TIMEOUT,
  );

  it(
    "keeps the copy's content as a conflicted copy where the writes do not each follow the one before, though the earliest was made from the server's version",
    async () => {
      const w = await world("fp-chain");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "first after" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      // Another writer's version the copy takes, which the second write is made on.
      const theirs = await w.client().updateItem(held.id, {
        properties: { body: "theirs" },
        version: held.version + 1,
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      value(await w.device.catchUp());
      value(
        await w.device.update(held.id, {
          properties: { summary: "second after" },
          version: held.version + 2,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      await restored({ w, id: held.id, held, base: "", image });
      expect((await queue(w.device)).length).toBeGreaterThan(0);

      w.writes.splice(0);
      await released(w);
      await released(w);
      expect(
        writesTo(w, `PATCH /items/${held.id}`),
        "the earliest write's base is the server's, yet an edit would lay the second write on content it was not made from",
      ).toEqual([]);
      expect(writesTo(w, "POST /items")[0]?.body).toMatchObject({
        conflicted_copy_of: held.id,
        properties: {
          title: "first after",
          body: "theirs",
          summary: "second after",
        },
      });
      expect(await itemOn(w, held.id)).toEqual({ title: "before the backup" });
    },
    TIMEOUT,
  );

  it(
    "keeps the content of a conflicted copy the server refused as a blocked write",
    async () => {
      const lost = await baseLost("fp-copy-refused");
      const { w } = lost;
      refuseCopies(w, 400, "validation_failed");
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      expect(writesTo(w, "POST /items").length).toBeGreaterThan(0);
      expect(await keptBlocked(w.device)).toHaveLength(1);
      const listed = await w.client().listItems({});
      expect(
        listed.data.data.filter(
          (item) => item.properties.title === "mine on theirs",
        ),
        "the server holds no copy",
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "asks again for the copy a release brings back under the ID it recorded and a fresh key",
    async () => {
      const lost = await baseLost("fp-copy-again");
      const { w } = lost;
      refuseCopies(w, 400, "validation_failed");
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      value(await w.device.drain());
      const first = writesTo(w, "POST /items").at(-1);
      expect(first?.body.id).toBeDefined();
      w.answerInstead(() => undefined);
      w.writes.splice(0);
      await released(w);
      await released(w);

      const [again] = writesTo(w, "POST /items");
      expect(again?.body.id).toBe(first?.body.id);
      expect(again?.key).not.toBe(first?.key);
      expect(again?.body).toMatchObject({ conflicted_copy_of: lost.id });
      expect(await blocked(w)).toEqual([]);
      const made = await w.client().getItem(String(again?.body.id));
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
    },
    TIMEOUT,
  );

  it(
    "records a fresh ID for a copy the server refuses 409 id_reused before it asks again",
    async () => {
      const lost = await baseLost("fp-copy-reused");
      const { w } = lost;
      let refused = 0;
      w.answerInstead((method, path) => {
        if (method !== "POST" || path !== "/items") return undefined;
        refused += 1;
        return refused === 1
          ? {
              status: 409,
              body: { error: { code: "id_reused", message: "taken" } },
            }
          : undefined;
      });
      w.writes.splice(0);
      value(await w.device.release({ reason: "server_restored" }));
      for (let pass = 0; pass < 3; pass += 1) value(await w.device.drain());

      const asked = writesTo(w, "POST /items");
      expect(asked.length).toBeGreaterThanOrEqual(2);
      expect(asked[1]?.body.id).not.toBe(asked[0]?.body.id);
      expect(await blocked(w)).toEqual([]);
      const made = await w.client().getItem(String(asked[1]?.body.id));
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
    },
    TIMEOUT,
  );

  it(
    "sends a release again with its body, key and IDs where no answer says whether the server took it",
    async () => {
      const lost = await lostEdit("fp-uncertain");
      const { w, id } = lost;
      await restored(lost);
      let lose = true;
      w.loseAnswers(
        (method, path) => lose && method === "PATCH" && path === `/items/${id}`,
      );
      w.writes.splice(0);
      value(await w.device.release({ reason: "server_restored" }));
      await w.device.drain();
      lose = false;
      value(await w.device.drain());

      const sentTwice = writesTo(w, `PATCH /items/${id}`);
      expect(sentTwice).toHaveLength(2);
      expect(sentTwice[1]?.body).toEqual(sentTwice[0]?.body);
      expect(sentTwice[1]?.key).toBe(sentTwice[0]?.key);
      expect(await itemOn(w, id)).toMatchObject({ title: "after the backup" });
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("a release refused because the item was not found", () => {
  it(
    "reads the item with the bin included on the next release, and releases the writes under the item it finds",
    async () => {
      const lost = await lostEdit("fp-refused-404");
      const { w, id } = lost;
      await restored(lost);
      let refused = false;
      w.answerInstead((method, path) => {
        if (method !== "PATCH" || path !== `/items/${id}` || refused)
          return undefined;
        refused = true;
        return {
          status: 404,
          body: { error: { code: "item_not_found", message: "no such item" } },
        };
      });
      await released(w);
      expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);

      const before = w.sent.length;
      await released(w);
      await released(w);
      const reads = w.sent
        .slice(before)
        .filter((line) => line.startsWith("GET /items/"));
      expect(
        reads,
        "the item was not read again before it was released",
      ).toContain(`GET /items/${id}`);
      expect(await blocked(w)).toEqual([]);
      expect(await itemOn(w, id)).toMatchObject({ title: "after the backup" });
    },
    TIMEOUT,
  );
});

/** The server's copy door refused, once or for every request. */
function refuseCopies(w: World, status: number, code: string): void {
  w.answerInstead((method, path) =>
    method === "POST" && path === "/items"
      ? { status, body: { error: { code, message: "refused" } } }
      : undefined,
  );
}

/** A lost edit whose base the restored server never held: another writer's two versions, which the copy took, then the device's edit on them. */
async function baseLost(label: string): Promise<Lost> {
  const w = await world(label);
  const held = await note(w.client(), "before the backup");
  value(await w.device.catchUp());
  const base = await printOf(w, held.id);
  const image = await w.original.image();
  for (const title of ["theirs", "theirs again"]) {
    const now = await w.client().getItem(held.id);
    const wrote = await w.client().updateItem(held.id, {
      properties: { title },
      version: now.data.item.version,
    });
    expect(wrote.ok, JSON.stringify(wrote.error)).toBe(true);
  }
  value(await w.device.catchUp());
  const mine = value(
    await w.device.update(held.id, {
      properties: { title: "mine on theirs" },
      version: held.version + 2,
    }),
  );
  expect(mine.base_version).toBe(held.version + 2);
  expect((await sent(w.device)).answered).toBe(1);
  const lost = { w, id: held.id, held, base, image };
  await restored(lost);
  expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
  return lost;
}

/** Another writer's edits to an item, each on the version it stands at. */
async function writeAfterRestore(
  w: World,
  id: string,
  titles: string[],
): Promise<void> {
  for (const title of titles) {
    const now = await w.client().getItem(id);
    const wrote = await w.client().updateItem(id, {
      properties: { title },
      version: now.data.item.version,
    });
    expect(wrote.ok, JSON.stringify(wrote.error)).toBe(true);
  }
}

describe("an item the copy held is compared with the restored server's by content", () => {
  it.each([
    ["fewer times", []],
    ["the same number of times", ["theirs"]],
    ["more times", ["theirs", "theirs again"]],
  ] as const)(
    "takes the copy's edit as lost where another writer has written the item %s since the backup and the server holds other content",
    async (_name, titles) => {
      const lost = await lostEdit(`fp-compare-${titles.length}`);
      const { w, id } = lost;
      await w.restore(lost.image);
      await writeAfterRestore(w, id, [...titles]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "after the backup",
      );
    },
    TIMEOUT,
  );

  it.each([
    ["the server's item", ["after the backup"]],
    ["the server's history", ["after the backup", "later"]],
  ] as const)(
    "takes the copy's edit as held where %s holds its version with its fingerprint",
    async (_name, titles) => {
      const lost = await lostEdit("fp-compare-held");
      const { w, id } = lost;
      await w.restore(lost.image);
      await writeAfterRestore(w, id, [...titles]);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await queue(w.device)).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("an edge the copy held is compared with the restored server's by content", () => {
  it.each([
    ["held", "holds the edge with the fingerprint the answer gave", 2],
    [
      "lost",
      "holds the edge at the version the answer gave with other content",
      3,
    ],
    ["lost", "holds the edge before the write", 0],
    [
      "lost",
      "holds the edge at a later version than the answer with other content",
      4,
    ],
  ] as const)(
    "takes this device's edge update as %s where the restored server %s",
    async (outcome, _name, weight) => {
      const { w, edgeId } = await edgeAfterRestoreBase(`fp-edge-${weight}`, {
        mine: 2,
        theirs: weight === 0 ? [] : weight === 4 ? [3, 4] : [weight],
      });
      if (outcome === "held") expect(await queue(w.device)).toEqual([]);
      else
        expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
    },
    TIMEOUT,
  );
});

describe("an edge this device wrote is compared by version and content through a hydration of another slice before any catch-up", () => {
  it.each([
    ["held", "another client moved the edge past this device's answer", false],
    [
      "lost",
      "the server was restored before the write and another client wrote the edge at its version",
      true,
    ],
  ] as const)(
    "takes this device's edge update as %s where %s",
    async (outcome, _name, restored) => {
      const w = await world(`fp-edge-other-slice-${outcome}`);
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const made = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const edgeId = made.data.edge.id;
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.updateEdge(edgeId, {
          properties: { weight: 2 },
          version: made.data.edge.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      if (restored) await w.restore(image);
      const theirs = await w.client().updateEdge(edgeId, {
        properties: { weight: 3 },
        version: made.data.edge.version + (restored ? 0 : 1),
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      if (outcome === "held") expect(await queue(w.device)).toEqual([]);
      else
        expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
    },
    TIMEOUT,
  );
});

/** An edge this device updated after a backup, and the restored server's edge another writer then moved. */
async function edgeAfterRestoreBase(
  label: string,
  weights: { mine: number; theirs: number[] },
): Promise<{ w: World; edgeId: string }> {
  const w = await world(label);
  const from = await note(w.client(), "from");
  const to = await note(w.client(), "to");
  const made = await w.client().createEdge({
    from_id: from.id,
    to_id: to.id,
    edge_type: "references",
    properties: { weight: 1 },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const edgeId = made.data.edge.id;
  value(await w.device.catchUp());
  const image = await w.original.image();
  value(
    await w.device.updateEdge(edgeId, {
      properties: { weight: weights.mine },
      version: made.data.edge.version,
    }),
  );
  expect((await sent(w.device)).answered).toBe(1);
  await w.restore(image);
  let version = made.data.edge.version;
  for (const weight of weights.theirs) {
    const moved = await w.client().updateEdge(edgeId, {
      properties: { weight },
      version,
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    version += 1;
  }
  expired(await w.device.catchUp());
  value(await w.device.hydrate(["core.note"], "library"));
  return { w, edgeId };
}

/** An edge another writer moved after a backup, which the copy took, and the restored server's edge once that writer has written it again. */
async function observedEdge(
  label: string,
  weights: number[],
): Promise<{ w: World; edgeId: string }> {
  const w = await world(label);
  const from = await note(w.client(), "from");
  const to = await note(w.client(), "to");
  const made = await w.client().createEdge({
    from_id: from.id,
    to_id: to.id,
    edge_type: "references",
    properties: { weight: 1 },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const edgeId = made.data.edge.id;
  value(await w.device.catchUp());
  const image = await w.original.image();
  const theirs = await w.client().updateEdge(edgeId, {
    properties: { weight: 2 },
    version: made.data.edge.version,
  });
  expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
  value(await w.device.catchUp());
  await w.restore(image);
  let version = made.data.edge.version;
  for (const weight of weights) {
    const again = await w.client().updateEdge(edgeId, {
      properties: { weight },
      version,
    });
    expect(again.ok, JSON.stringify(again.error)).toBe(true);
    version += 1;
  }
  expired(await w.device.catchUp());
  value(await w.device.hydrate(["core.note"], "library"));
  return { w, edgeId };
}

describe("an edge the copy only took is compared with the restored server's by content", () => {
  it(
    "takes the edge as held where the restored server holds the edge with the copy's fingerprint",
    async () => {
      const { w } = await observedEdge("fp-observed-same", [2]);
      expect(await queue(w.device)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "takes the edge as held where the restored server holds the edge at a later version",
    async () => {
      const { w } = await observedEdge("fp-observed-later", [3, 4]);
      expect(await queue(w.device)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([
    ["at the same version with other content", [5]],
    ["at an earlier version", []],
  ] as const)(
    "takes the edge as lost where the restored server holds the edge %s",
    async (_name, weights) => {
      const { w, edgeId } = await observedEdge("fp-observed-lost", [
        ...weights,
      ]);
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
    },
    TIMEOUT,
  );
});

describe("an edge this device wrote and another client then moved is compared as one the copy only took", () => {
  it(
    "takes the edge as lost where the restored server holds it behind the later change the copy took over this device's update",
    async () => {
      const w = await world("fp-edge-written-then-taken");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const made = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const edgeId = made.data.edge.id;
      value(await w.device.catchUp());
      value(
        await w.device.updateEdge(edgeId, {
          properties: { weight: 2 },
          version: made.data.edge.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const theirs = async (weight: number, version: number) => {
        const moved = await w.client().updateEdge(edgeId, {
          properties: { weight },
          version,
        });
        expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      };
      await theirs(3, made.data.edge.version + 1);
      const image = await w.original.image();
      await theirs(4, made.data.edge.version + 2);
      value(await w.device.catchUp());
      expect(value(await w.device.edge(edgeId)).properties.weight).toBe(4);
      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
    },
    TIMEOUT,
  );
});

describe("a change of state this device made is put back only against the state and content it was judged on", () => {
  it(
    "puts back an archive as a transition from the state the server's item was in, naming its version and fingerprint",
    async () => {
      const w = await world("fp-archive");
      const held = await note(w.client(), "archived after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.transitionItem(held.id, "archived"));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["transition_item", held.id],
      ]);
      const print = await printOf(w, held.id);

      w.writes.splice(0);
      await released(w);
      const [transition] = writesTo(w, `POST /items/${held.id}/transition`);
      expect(transition?.body).toMatchObject({
        state: "archived",
        from: "active",
      });
      expect(Object.fromEntries(transition?.query ?? [])).toEqual({
        version: String(held.version),
        fingerprint: print,
      });
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.state).toBe("archived");
    },
    TIMEOUT,
  );

  it(
    "puts back a restore from the bin naming the version and fingerprint of the server's item",
    async () => {
      const w = await world("fp-unbin");
      const held = await note(w.client(), "in the bin before the backup");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      value(await w.device.restoreItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      const binned = await w.client().getItem(held.id, "trashed");
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);

      w.writes.splice(0);
      await released(w);
      const [restore] = writesTo(w, `POST /items/${held.id}/restore`);
      expect(Object.fromEntries(restore?.query ?? [])).toEqual({
        version: String(held.version),
        fingerprint: binned.data.item.fingerprint,
      });
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.state).toBe("active");
    },
    TIMEOUT,
  );

  it.each([
    "sent in that order",
    "where another client restored the item before the restore went",
  ])(
    "puts back an archive of an item the restored server holds in the bin as a restore and then an archive that waits on it, %s",
    async (path) => {
      const restoredFirst = path !== "sent in that order";
      const w = await world(`fp-archive-binned-${String(restoredFirst)}`);
      const held = await note(w.client(), "in the bin before the backup");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      value(await w.device.restoreItem(held.id));
      value(await w.device.addTag(held.id, "kept"));
      value(await w.device.transitionItem(held.id, "archived"));
      expect((await sent(w.device)).answered).toBe(3);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["add_tag", held.id],
        ["restore_item", held.id],
        ["transition_item", held.id],
      ]);
      const binned = await w.client().getItem(held.id, "trashed");
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
      expect(binned.ok && binned.data.metadata.tags).toEqual([]);
      if (restoredFirst) {
        const restored = await w.client().restoreItem(held.id);
        expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      }

      w.writes.splice(0);
      await released(w);
      const moves = w.writes.filter((write) =>
        [
          `POST /items/${held.id}/restore`,
          `POST /items/${held.id}/tags`,
          `POST /items/${held.id}/transition`,
        ].includes(write.line),
      );
      expect(
        moves.map((write) => write.line),
        "the tag went before the restore, or a restore another client met held the rest",
      ).toEqual([
        `POST /items/${held.id}/restore`,
        `POST /items/${held.id}/tags`,
        `POST /items/${held.id}/transition`,
      ]);
      const archive = moves[2];
      expect(archive?.body).toMatchObject({
        state: "archived",
        from: "active",
      });
      expect(Object.fromEntries(archive?.query ?? [])).toEqual({
        version: String(held.version),
        fingerprint: binned.data.item.fingerprint,
      });
      const left = await queue(w.device);
      expect(
        left.map((write) => `${write.kind} ${write.verdict ?? ""}`),
        "the restore another client met stayed queued, or held the rest",
      ).toEqual([
        ...(restoredFirst ? [] : ["restore_item accepted"]),
        "add_tag accepted",
        "transition_item accepted",
      ]);
      const read = await w.client().getItem(held.id, "any");
      expect(read.ok && read.data.item.state).toBe("archived");
      expect(read.ok && read.data.metadata.tags).toEqual(["kept"]);
    },
    TIMEOUT,
  );

  it(
    "takes out a lone restore another client met, sending it once",
    async () => {
      const w = await world("fp-restore-met");
      const held = await note(w.client(), "in the bin before the backup");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      value(await w.device.restoreItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["restore_item", held.id]]);
      const restored = await w.client().restoreItem(held.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);

      w.writes.splice(0);
      await released(w);
      expect(await queue(w.device)).toEqual([]);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(
        w.writes
          .filter((write) => write.line === `POST /items/${held.id}/restore`)
          .map((write) => write.line),
        "the restore was sent again after another client met it",
      ).toEqual([`POST /items/${held.id}/restore`]);
      expect(value(await w.device.get(held.id)).state).toBe("active");
    },
    TIMEOUT,
  );

  it(
    "keeps a lone restore another client met and then archived as a move to active from archived, and sends the tag that waited on it",
    async () => {
      const w = await world("fp-restore-moved-on");
      const held = await note(w.client(), "in the bin before the backup");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      value(await w.device.restoreItem(held.id));
      value(await w.device.addTag(held.id, "kept"));
      expect((await sent(w.device)).answered).toBe(2);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["add_tag", held.id],
        ["restore_item", held.id],
      ]);
      const restored = await w.client().restoreItem(held.id);
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      const archived = await w.client().transitionItem(held.id, "archived");
      expect(archived.ok, JSON.stringify(archived.error)).toBe(true);

      w.writes.splice(0);
      await released(w);
      const left = await queue(w.device);
      expect(
        left.map(
          (write) =>
            `${write.kind} ${write.verdict ?? ""} ${write.reason ?? ""}`,
        ),
        "the person's restore was dropped, or the tag was held behind it",
      ).toEqual([
        "transition_item blocked server_restored",
        "add_tag accepted ",
      ]);
      expect(left[0]?.body).toMatchObject({
        state: "active",
        from: "archived",
      });
      const found = await w.client().getItem(held.id, "any");
      expect(found.ok, JSON.stringify(found.error)).toBe(true);
      expect(found.ok && found.data.item.state).toBe("archived");
      expect(found.ok && found.data.metadata.tags).toEqual(["kept"]);

      value(await w.device.release({ id: left[0]?.id ?? "" }));
      value(await w.device.drain());
      const [transition] = writesTo(w, `POST /items/${held.id}/transition`);
      expect(transition?.body).toMatchObject({
        state: "active",
        from: "archived",
      });
      expect(Object.fromEntries(transition?.query ?? [])).toEqual({
        version: String(found.ok && found.data.item.version),
        fingerprint: found.ok && found.data.item.fingerprint,
      });
      expect(writesTo(w, `POST /items/${held.id}/restore`)).toHaveLength(1);
      const read = await w.client().getItem(held.id);
      expect(read.ok && read.data.item.state).toBe("active");
    },
    TIMEOUT,
  );

  it(
    "puts back an edit of an item the restored server holds in the bin after the restore and the archive, waiting on the restore",
    async () => {
      const w = await world("fp-edit-binned");
      const held = await note(w.client(), "in the bin before the backup");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      const image = await w.original.image();
      value(await w.device.restoreItem(held.id));
      value(
        await w.device.update(held.id, {
          properties: { title: "edited after the backup" },
          version: held.version,
        }),
      );
      value(await w.device.transitionItem(held.id, "archived"));
      expect((await sent(w.device)).answered).toBe(3);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([
        ["restore_item", held.id],
        ["transition_item", held.id],
        ["update_item", held.id],
      ]);
      const binned = await w.client().getItem(held.id, "trashed");
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);

      w.writes.splice(0);
      await released(w);
      const moves = w.writes.filter((write) =>
        [
          `POST /items/${held.id}/restore`,
          `POST /items/${held.id}/transition`,
          `PATCH /items/${held.id}`,
          "POST /items",
        ].includes(write.line),
      );
      expect(
        moves.map((write) => write.line),
        "the edit went before the restore, or as a copy",
      ).toEqual([
        `POST /items/${held.id}/restore`,
        `POST /items/${held.id}/transition`,
        `PATCH /items/${held.id}`,
      ]);
      expect(
        (await queue(w.device)).map(
          (write) => `${write.kind} ${write.verdict ?? ""}`,
        ),
      ).toEqual([
        "restore_item accepted",
        "transition_item accepted",
        "update_item accepted",
      ]);
      const read = await w.client().getItem(held.id, "any");
      expect(read.ok && read.data.item.state).toBe("archived");
      expect(read.ok && read.data.item.properties.title).toBe(
        "edited after the backup",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back a trash that named an item alone naming the state, version and fingerprint of the server's item",
    async () => {
      const w = await world("fp-named");
      const held = await note(w.client(), "settings");
      const child = await note(w.client(), "kept child");
      await parentOf(w.client(), held.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.trashNamedItem(held.id));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate(["core.note"], "library"));
      const print = await printOf(w, held.id);

      w.writes.splice(0);
      await released(w);
      const [entry] = writesTo(w, "POST /items/trash-named");
      expect(entry?.body).toEqual({
        items: [
          {
            id: held.id,
            version: held.version,
            fingerprint: print,
            from: "active",
          },
        ],
      });
    },
    TIMEOUT,
  );
});

describe("a write the device sent and no event has shown stays in the copy until it is retired", () => {
  it(
    "keeps the content of an answered edit through the fill where the server holds another writer's text at the version it made",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("fp-unretired");
      const held = await note(w.client(), "before the backup");
      const cursor = value(await w.device.catchUp()).cursor;
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      await writeAfterRestore(w, held.id, ["theirs"]);
      await ageLogPast(w, image, cursor, signal);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.in_place).toBe(true);

      expect(await keptBlocked(w.device)).toEqual([["update_item", held.id]]);
      expect(value(await w.device.get(held.id)).properties.title).toBe(
        "after the backup",
      );
    },
  );
});

describe("an edge write or delete the stream did not show is read where the log aged past the copy's cursor", () => {
  async function agedEdge(
    label: string,
    signal: AbortSignal,
    change: "update" | "delete",
    sameAsServer = false,
  ): Promise<{ w: World; edgeId: string }> {
    const w = await world(label);
    const from = await note(w.client(), "from");
    const to = await note(w.client(), "to");
    const made = await w.client().createEdge({
      from_id: from.id,
      to_id: to.id,
      edge_type: "references",
      properties: { weight: 1 },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const edgeId = made.data.edge.id;
    const cursor = value(await w.device.catchUp()).cursor;
    const image = await w.original.image();
    if (change === "update")
      value(
        await w.device.updateEdge(edgeId, {
          properties: { weight: 2 },
          version: made.data.edge.version,
        }),
      );
    else value(await w.device.deleteEdge(edgeId));
    expect((await sent(w.device)).answered).toBe(1);
    await w.restore(image);
    if (sameAsServer) {
      const same = await w.client().updateEdge(edgeId, {
        properties: { weight: 2 },
        version: made.data.edge.version,
      });
      expect(same.ok, JSON.stringify(same.error)).toBe(true);
    }
    await ageLogPast(w, image, cursor, signal);
    expect(expired(await w.device.catchUp())).toBe("copy_expired");
    const filled = value(await w.device.hydrate(["core.note"], "library"));
    expect(
      filled.in_place,
      "the copy took the log as aged out, not as a server restored to an earlier point",
    ).toBe(true);
    return { w, edgeId };
  }

  it(
    "takes the latest edge update as lost where the server holds the edge with other content",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, edgeId } = await agedEdge("fp-aged-edge", signal, "update");
      expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
    },
  );

  it(
    "takes the latest edge update as held where the server holds the edge with the fingerprint its answer gave",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w } = await agedEdge("fp-aged-edge-held", signal, "update", true);
      expect(await queue(w.device)).toEqual([]);
    },
  );

  it(
    "takes a delete of an edge as lost where the server holds the edge",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const { w, edgeId } = await agedEdge("fp-aged-delete", signal, "delete");
      expect(await keptBlocked(w.device)).toEqual([["delete_edge", edgeId]]);
    },
  );
});

describe("a copy that holds no fingerprint is judged by number and time alone", () => {
  async function restoredBehindTheLastEvent(
    label: string,
    withFingerprints: boolean,
    otherEvent: boolean,
  ): Promise<string> {
    const w = await world(label);
    value(await w.device.catchUp());
    const image = await w.original.image();
    await note(w.client(), "taken by the copy");
    expect(value(await w.device.catchUp()).applied).toBe(1);
    const taken = lastEventPrint(w.device.store);
    // The witness: the event the copy took last is held with its fingerprint.
    expect(taken.split(" ").at(-1)).toMatch(/^1:/);
    if (!withFingerprints) {
      const kept = withoutLastEventFingerprint(w.device.store);
      expect(kept, "the print lost only its fingerprint").toBe(
        taken.split(" ").slice(0, -1).join(" "),
      );
      expect(lastEventPrint(w.device.store).split(" ")).toHaveLength(
        taken.split(" ").length - 1,
      );
    }
    if (!otherEvent) {
      // The backup holds the event the copy took last.
      await w.restore(await w.original.image());
    } else {
      await w.restore(image);
      await note(w.client(), "written after the restore");
    }
    return expired(await w.device.catchUp());
  }

  it(
    "expires a copy whose last event, kept without a fingerprint, the restored server numbers as an event written at another time",
    async () => {
      expect(
        await restoredBehindTheLastEvent("fp-anchor-time", false, true),
      ).toBe("copy_expired");
    },
    TIMEOUT,
  );

  it(
    "does not count a missing fingerprint of the last event it took as a difference",
    async () => {
      expect(
        await restoredBehindTheLastEvent("fp-anchor-level", true, false),
        "the witness: a copy level with the restored server's log is not expired",
      ).toBe("caught up");
      expect(
        await restoredBehindTheLastEvent("fp-anchor-missing", false, false),
      ).toBe("caught up");
    },
    TIMEOUT,
  );
});

describe("row writes kept before the device kept row bases", () => {
  it(
    "records the row the copy holds beneath the writes as the base of each kept operation when the store is upgraded",
    async () => {
      const w = await world("fp-rows-unbased");
      const [a, b] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "fpunbased", [
        [put(a, 1), put(b, 2)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.writeRows(item, "steps", [
          { op: "patch", id: a, values: { note: "mine" } },
          { op: "delete", id: b },
        ]),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      value(await w.device.forget());
      await w.restore(image);
      expired(await w.device.catchUp());
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      await upgraded(w.device, [type]);
      value(await w.device.fillTables());
      expect(
        (await queue(w.device)).map((write) => [write.kind, write.verdict]),
        "the upgrade kept the write blocked",
      ).toEqual([["write_rows", "blocked"]]);

      const held = await serverRows(w.client(), item);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(rowWritesTo(w, item, from)).toEqual([
        [
          { op: "patch", id: a, values: { note: "mine" }, ...named(held[a]) },
          { op: "delete", id: b, ...named(held[b]) },
        ],
      ]);
    },
    TIMEOUT,
  );
});

describe("a restore keeps what the person did, whatever the copy last read of it", () => {
  it(
    "puts back this device's delete whose read-back the restored server answered with the row from before it, with what it took",
    async () => {
      const w = await world("fp-trash-read-back");
      const root = await note(w.client(), "deleted here");
      const child = await note(w.client(), "taken with it");
      await parentOf(w.client(), root.id, child.id);
      value(await w.device.catchUp());
      const image = await w.original.image();
      // The read-back after the delete is lost, so the copy still holds the row from before it beneath the trashed one.
      w.loseAnswers(
        (method, path) => method === "GET" && path === `/items/${root.id}`,
      );
      value(await w.device.deleteItem(root.id));
      expect((await sent(w.device)).answered).toBe(1);
      w.loseAnswers(() => false);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      // The delete stays answered in the queue, its read-back owed.
      expect(
        (await queue(w.device)).map((write) => [
          write.kind,
          write.item_id,
          write.verdict,
          write.reason ?? null,
        ]),
      ).toEqual([
        ["delete_item", root.id, "accepted", null],
        ["transition_item", root.id, "blocked", "server_restored"],
      ]);

      await released(w);
      for (const id of [root.id, child.id]) {
        const read = await w.client().getItem(id, "any");
        expect(read.ok, JSON.stringify(read.error)).toBe(true);
        expect(read.data.item.state, id).toBe("trashed");
      }
    },
    TIMEOUT,
  );

  it(
    "puts back this device's edit of a read-only item a restored server lost",
    async () => {
      const w = await world("fp-read-only-edit");
      const connector = await readOnlyWriter(w);
      const held = await readOnlyNote(connector, "read only");
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held, {
          properties: { title: "edited here" },
          version: value(await w.device.get(held)).version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await keptBlocked(w.device)).toEqual([["update_item", held]]);

      await released(w);
      expect(await title(w.client(), held)).toBe("edited here");
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a read-only item made since the backup that this device never wrote",
    async () => {
      const w = await world("fp-read-only-theirs");
      const connector = await readOnlyWriter(w);
      const mine = await readOnlyNote(connector, "mine");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const theirs = await readOnlyNote(connector, "theirs");
      value(
        await w.device.update(mine, {
          properties: { title: "edited here" },
          version: value(await w.device.get(mine)).version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      expect(value(await w.device.get(theirs)).read_only).toBe(true);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));
      // The edit is the witness: the same restore keeps what this device wrote.
      expect(await keptBlocked(w.device)).toEqual([["update_item", mine]]);
    },
    TIMEOUT,
  );

  it(
    "sends again under a fresh key an edit refused where the server has not filled the fingerprint of the version it names",
    async () => {
      const w = await world("fp-unfilled");
      const held = await note(w.client(), "before");
      value(await w.device.catchUp());
      const read = await w.client().getItem(held.id);
      expect(read.ok, JSON.stringify(read.error)).toBe(true);
      // The refusal a server still filling fingerprints gives (`versions/fingerprint-unfilled-null`).
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${held.id}`
          ? {
              status: 409,
              body: {
                error: {
                  code: "ancestor_unavailable",
                  message: "the base is not proven",
                },
                current: { ...read.data.item, fingerprint: null },
                requested_version: held.version,
              },
            }
          : undefined,
      );
      w.writes.splice(0);
      value(
        await w.device.update(held.id, {
          properties: { title: "mine" },
          version: held.version,
        }),
      );
      value(await w.device.drain());
      expect(writesTo(w, `PATCH /items/${held.id}`)).toHaveLength(1);
      expect(await blocked(w)).toEqual([]);

      w.answerInstead(() => undefined);
      value(await w.device.drain());

      expect(await title(w.client(), held.id)).toBe("mine");
      const edits = writesTo(w, `PATCH /items/${held.id}`);
      expect(edits).toHaveLength(2);
      for (const edit of edits)
        expect(edit.body).toMatchObject({
          version: held.version,
          fingerprint: read.data.item.fingerprint,
        });
      expect(edits[0]?.key).not.toBe(edits[1]?.key);
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "makes an item again from the edit it holds where an edit released from ancestor_unavailable finds the item gone",
    async () => {
      const w = await world("fp-unproven-gone");
      const held = await note(w.client(), "before");
      value(await w.device.catchUp());
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${held.id}`
          ? {
              status: 409,
              body: {
                error: {
                  code: "ancestor_unavailable",
                  message: "the base is not proven",
                },
              },
            }
          : undefined,
      );
      value(
        await w.device.update(held.id, {
          properties: { title: "mine" },
          version: held.version,
        }),
      );
      value(await w.device.drain());
      expect(await blocked(w)).toEqual(["update_item ancestor_unavailable"]);
      w.answerInstead(() => undefined);
      const binned = await w.client().deleteItem(held.id);
      expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
      const purged = await w.client().purgeItem(held.id);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
      expect((await w.client().getItem(held.id)).status).toBe(404);

      w.writes.splice(0);
      value(await w.device.release({ reason: "ancestor_unavailable" }));
      value(await w.device.drain());
      value(await w.device.drain());

      expect(writesTo(w, `PATCH /items/${held.id}`)).toEqual([]);
      const [made] = writesTo(w, "POST /items");
      expect(made?.body).toMatchObject({
        id: held.id,
        mode: "create_only",
        properties: { title: "mine" },
      });
      expect(await title(w.client(), held.id)).toBe("mine");
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );
});

describe("what a restored server lost is put back by content, through repeats, other devices and restores", () => {
  it(
    "makes no conflict and no copy where the lost writes took the content back to what the restored server holds",
    async () => {
      const lost = await lostEdit("fp-a-b-a", [
        { title: "after the backup" },
        { title: "before the backup" },
      ]);
      const { w, id } = lost;
      expect(value(await w.device.get(id)).version).toBe(lost.held.version + 2);
      await restored(lost);
      w.writes.splice(0);
      await released(w);
      await released(w);

      expect(writesTo(w, `PATCH /items/${id}`)).toEqual([]);
      expect(writesTo(w, "POST /items")).toEqual([]);
      expect(await blocked(w)).toEqual([]);
      const read = await w.client().getItem(id);
      expect(read.ok && read.data.item.version).toBe(lost.held.version);
      expect(await itemOn(w, id)).toMatchObject({ title: "before the backup" });
      expect(value(await w.device.get(id)).properties.title).toBe(
        "before the backup",
      );
    },
    TIMEOUT,
  );

  it.each([
    ["the device that wrote first releases first", false],
    ["the device that wrote second releases first", true],
  ] as const)(
    "puts back two devices' lost versions of one item without overwriting either, where %s",
    async (_name, secondFirst) => {
      const w = await world(`fp-two-devices-${String(secondFirst)}`);
      const held = await note(w.client(), "before the backup");
      const other = w.deviceWith(
        await w.keyFor({ "core.note": "write" }),
        `fp-two-devices-other-${String(secondFirst)}`,
      );
      value(await other.hydrate(["core.note"], "library"));
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "first device" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      value(await other.catchUp());
      value(
        await other.update(held.id, {
          properties: { title: "second device" },
          version: held.version + 1,
        }),
      );
      expect((await sent(other)).answered).toBe(1);

      await w.restore(image);
      for (const device of [w.device, other]) {
        expect(expired(await device.catchUp())).toBe("copy_expired");
        value(await device.hydrate(["core.note"], "library"));
        expect(await keptBlocked(device)).toEqual([["update_item", held.id]]);
      }
      const order = secondFirst ? [other, w.device] : [w.device, other];
      w.writes.splice(0);
      for (const device of order) {
        value(await device.release({ reason: "server_restored" }));
        value(await device.drain());
        value(await device.drain());
      }

      const copies = writesTo(w, "POST /items").map((write) => write.body);
      if (secondFirst) {
        // The second device's base is a version the restored server never had, so its text goes beside the item.
        expect(copies).toEqual([
          expect.objectContaining({
            conflicted_copy_of: held.id,
            properties: expect.objectContaining({ title: "second device" }),
          }),
        ]);
        expect(await itemOn(w, held.id)).toMatchObject({
          title: "first device",
        });
      } else {
        // The second device's base is the version the first device's release put back.
        expect(copies).toEqual([]);
        expect(await itemOn(w, held.id)).toMatchObject({
          title: "second device",
        });
      }
      expect(await blocked(w)).toEqual([]);
      for (const device of [w.device, other])
        expect(
          (await queue(device)).filter((write) => write.verdict === "blocked"),
        ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "puts back the same edit again where the server is restored a second time to before it",
    async () => {
      const w = await world("fp-restored-twice");
      const held = await note(w.client(), "before the backup");
      value(await w.device.catchUp());
      const base = await printOf(w, held.id);
      const first = await w.original.image();
      // The same backup, put back a second time once the first restore took the edit again.
      const second = await w.original.image();
      value(
        await w.device.update(held.id, {
          properties: { title: "after the backup" },
          version: held.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      const lost: Lost = { w, id: held.id, held, base, image: first };
      const { id } = lost;
      await restored(lost);
      await released(w);
      expect(await itemOn(w, id)).toMatchObject({ title: "after the backup" });
      value(await w.device.forget());

      await restored({ ...lost, image: second });
      expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);
      w.writes.splice(0);
      await released(w);
      const [edit] = writesTo(w, `PATCH /items/${id}`);
      expect(edit?.body).toMatchObject({
        version_match: "exact",
        version: lost.held.version,
        fingerprint: lost.base,
      });
      expect(writesTo(w, "POST /items")).toEqual([]);
      expect(await itemOn(w, id)).toMatchObject({ title: "after the backup" });
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );
});
