import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  afterFirstScheduledBackup,
  attentionOf,
  ownerOf,
} from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { clientsFor } from "../../utils/own-blob-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Boots a server of its own: one refused entry holds every export and backup on the instance.
const SETTING = "max_bulk_request_bytes";
const DEFAULT_LIMIT = 16_777_216;
const LARGEST_LIMIT = 33_554_432;
const LOWERED = 2048;
const PURGE = "purge it from the bin";
const HISTORY = "removes the item with its whole history";
const folder = tempFolder("marfa-export-advice-");
let server: FreshServer;
let working: MarfaClient;
const made: string[] = [];

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);
  server = await bootFreshServer("export-refused-advice", {
    MARFA_OBJECT_STORE_BUCKET: "",
    MARFA_BACKUP_PATH: folder,
    MARFA_BACKUP_INTERVAL_SECONDS: "31536000",
  });
  await afterFirstScheduledBackup(server, signal);
  working = clientsFor(server).working;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
  rmSync(folder, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

// What a failed try leaves would refuse every export of the next.
afterEach(async () => {
  await server.clearFault();
  await limitedTo(DEFAULT_LIMIT);
  for (const id of made.splice(0)) {
    await working.deleteItem(id);
    await working.purgeItem(id);
  }
});

interface Refused {
  code: string;
  message: string;
  details: {
    entry: { kind: string; id: string; field: string | null };
    setting?: string;
    least_value?: number;
  };
}

async function exported(): Promise<Refused | null> {
  const answer = await fetch(`${server.apiUrl}/export?format=archive`, {
    headers: { Authorization: `Bearer ${server.workingKey}` },
  });
  if (answer.status === 200) {
    await answer.arrayBuffer();
    return null;
  }
  expect(answer.status).toBe(409);
  const { error } = (await answer.json()) as { error: Refused };
  expect(error.code).toBe("export_entry_unrestorable");
  return error;
}

function ok<T>(answer: ApiResponse<T>): T {
  expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
  return answer.data;
}

const backedUp = () => ownerOf(server).runBackup();

async function limitedTo(bytes: number): Promise<void> {
  ok(await ownerOf(server).patchConfig({ [SETTING]: bytes }));
}

async function created(type: string, properties: Record<string, unknown>) {
  const { item } = ok(await working.createItem({ type, properties }));
  made.push(item.id);
  return item;
}

const note = (properties: Record<string, unknown>) =>
  created("core.note", properties);

async function purged(id: string): Promise<void> {
  ok(await working.deleteItem(id));
  ok(await working.purgeItem(id));
}

describe("the advice of a refused archive export", () => {
  it("names max_bulk_request_bytes and the least value that lets the properties of an item, an earlier version or an edge through, and that value does", async () => {
    const ends = [await note({ body: "from" }), await note({ body: "to" })];
    const item = await note({ body: "x".repeat(4096) });
    const about = ok(
      await working.createEdge({
        from_id: ends[0]!.id,
        to_id: ends[1]!.id,
        edge_type: "about",
        properties: { why: "y".repeat(3000) },
      }),
    ).edge;
    // The witness: at the limit they were written under, all of it goes.
    expect(await exported()).toBeNull();

    const follow = async (
      entry: { kind: string; id: string; field: string },
      next: number,
    ) => {
      await limitedTo(LOWERED);
      const refused = await exported();
      expect(refused?.details).toMatchObject({ entry, setting: SETTING });
      const least = refused!.details.least_value!;
      expect(refused!.message).toContain(
        `Set ${SETTING} to at least ${String(least)}, here and on any instance that restores the archive.`,
      );
      await limitedTo(least - 1);
      expect((await exported())?.details.entry).toMatchObject(entry);
      await limitedTo(least);
      const after = await exported();
      expect(after?.details.entry.id ?? null).not.toBe(entry.id);
      expect(least).toBeGreaterThan(next);
    };
    await follow({ kind: "item", id: item.id, field: "properties" }, 4096);
    ok(
      await working.updateItem(item.id, {
        version: item.version,
        properties: { body: "short now" },
      }),
    );
    await follow(
      { kind: "item", id: item.id, field: "versions.1.properties" },
      4096,
    );
    await limitedTo(LOWERED);
    const version = await exported();
    expect(version?.message).not.toMatch(/correct/i);
    expect(version?.message).toContain("doesn't help");
    expect(version?.message).not.toContain("version_max_versions");
    await purged(item.id);
    await follow({ kind: "edge", id: about.id, field: "properties" }, 3000);
    expect(await exported()).toBeNull();

    // The other way for an edge, which keeps no earlier version.
    await limitedTo(LOWERED);
    expect((await exported())?.message).toContain("shorten the edge's");
    ok(
      await working.updateEdge(about.id, {
        version: about.version,
        properties: { why: "short" },
      }),
    );
    expect(await exported()).toBeNull();
  });

  it("says what a purge costs where an item or an earlier version is past the largest value the setting takes, and that it lets the archive through", async () => {
    const current = await note({ body: "current" });
    const edited = await note({ body: "edited" });
    ok(
      await working.updateItem(edited.id, {
        version: edited.version,
        properties: { body: "edited again" },
      }),
    );
    withInstanceDatabase(server.sqlitePath, (db) => {
      const long = `jsonb_set(properties, '$.body', hex(zeroblob(${String(LARGEST_LIMIT / 2)})))`;
      db.prepare(`UPDATE items SET properties = ${long} WHERE id = ?`).run(
        current.id,
      );
      db.prepare(
        `UPDATE item_versions SET properties = ${long}
         WHERE item_seq = (SELECT seq FROM items WHERE id = ?)`,
      ).run(edited.id);
    });
    await limitedTo(LARGEST_LIMIT);
    for (const [id, field] of [
      [current.id, "properties"],
      [edited.id, "versions.1.properties"],
    ] as const) {
      const refused = await exported();
      expect(refused?.details.entry).toMatchObject({ id, field });
      expect(refused?.message).toContain(PURGE);
      expect(refused?.message).toContain(HISTORY);
      expect(refused?.message).toContain(
        id === edited.id
          ? "The version policy can remove it as it ages"
          : "No change to the item helps",
      );
      expect(refused?.message).toContain(`no value of ${SETTING}`);
      expect(refused?.message).not.toContain("version_max_versions");
      expect(refused?.message).not.toMatch(/correct/i);
      expect(refused?.details).not.toHaveProperty("setting");
      expect(refused?.details).not.toHaveProperty("least_value");
      await purged(id);
    }
    expect(await exported()).toBeNull();
  });

  it("says to shorten the extensions of an item whose line is past what a restore reads, and that does", async () => {
    const item = await note({ body: "short" });
    ok(
      await working.setItemExtension(item.id, "conformance", {
        held: "z".repeat(4096),
      }),
    );
    await server.setFault(`limit:archive-line=${String(LOWERED)}`);
    const refused = await exported();
    expect(refused?.details.entry.id).toBe(item.id);
    expect(refused?.message).toContain("Shorten or remove its extensions.");
    ok(await working.deleteItemExtension(item.id, "conformance"));
    expect(await exported()).toBeNull();
  });

  it("says how to correct an item its type no longer takes, in the bin and out of it, and how to be rid of an edge its type no longer takes", async () => {
    const fresh = randomUUID().slice(0, 8);
    const type = `conformance.advised-${fresh}`;
    const fields = {
      title: { type: "string" as const, required: true },
      starts_at: { type: "datetime" as const },
      recurrence: { type: "array" as const, items_type: "string" as const },
    };
    ok(await working.registerType({ id: type, version: 1, fields }));
    const series = (title: string) =>
      created(type, {
        title,
        starts_at: "2041-01-15T09:00:00.000Z",
        recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"],
      });
    const live = await series("live");
    const binned = await series("binned");
    ok(await working.deleteItem(binned.id));
    expect(await exported()).toBeNull();
    ok(
      await working.replaceType(type, {
        version: 2,
        parent: "core.event",
        fields,
      }),
    );

    const refusedLive = await exported();
    expect(refusedLive?.details.entry.id).toBe(live.id);
    expect(refusedLive?.message).toContain("Correct it or its type.");
    ok(
      await working.updateItem(live.id, {
        version: live.version,
        properties: { recurrence: ["RRULE:FREQ=YEARLY"] },
      }),
    );
    // Its first version still holds the rule its type refuses, and no export minds.
    expect(await exported()).toBeNull();
    // An export leaves out the bin, and a backup does not.
    const refusedBinned = (await backedUp()).error?.error;
    expect(refusedBinned?.details).toMatchObject({ entry: { id: binned.id } });
    expect(refusedBinned?.message).toContain("Restore the item from the bin");
    ok(await working.restoreItem(binned.id));
    ok(
      await working.updateItem(binned.id, {
        version: binned.version,
        properties: { recurrence: ["RRULE:FREQ=YEARLY"] },
      }),
    );
    expect((await backedUp()).status).toBe(200);

    const edgeType = `conformance-advised-${fresh}`;
    const registered = {
      id: edgeType,
      label: "Advised",
      cardinality: "many-to-many" as const,
    };
    const owner = ownerOf(server);
    ok(await owner.registerEdgeType(registered));
    const edge = ok(
      await working.createEdge({
        from_id: live.id,
        to_id: binned.id,
        edge_type: edgeType,
      }),
    ).edge;
    ok(await owner.deleteEdgeType(edgeType, true));
    ok(
      await owner.registerEdgeType({
        ...registered,
        to_type_constraints: ["core.note"],
      }),
    );
    const refusedEdge = await exported();
    expect(refusedEdge?.details.entry).toMatchObject({
      kind: "edge",
      id: edge.id,
    });
    expect(refusedEdge?.message).toContain("Delete the edge");
    expect(refusedEdge?.message).toContain("constraints");
    ok(
      await owner.registerEdgeType({
        ...registered,
        to_type_constraints: ["core.note", type],
        evolve_constraints: true,
      }),
    );
    expect(await exported()).toBeNull();
    ok(await working.deleteEdge(edge.id));
  });

  it("says only to delete an edge of a shipped edge type whose items it no longer takes, and that does", async () => {
    const shelf = `conformance.shelf-${randomUUID().slice(0, 8)}`;
    const fields = { title: { type: "string" as const, required: true } };
    ok(
      await working.registerType({
        id: shelf,
        version: 1,
        fields,
        roles: ["container"],
      }),
    );
    const member = await note({ body: "member" });
    const held = await created(shelf, { title: "shelf" });
    const edge = ok(
      await working.createEdge({
        from_id: member.id,
        to_id: held.id,
        edge_type: "in-collection",
      }),
    ).edge;
    expect(await exported()).toBeNull();
    ok(await working.replaceType(shelf, { version: 2, fields, roles: [] }));

    const refused = await exported();
    expect(refused?.details.entry).toMatchObject({ kind: "edge", id: edge.id });
    expect(refused?.message).toContain("Delete the edge.");
    expect(refused?.message).not.toMatch(/constraints/);
    ok(await working.deleteEdge(edge.id));
    expect(await exported()).toBeNull();
  });

  it("gives the same advice for a backup, in its answer and in the concerns", async () => {
    const item = await note({ body: "x".repeat(4096) });
    await limitedTo(LOWERED);
    const refused = await exported();
    expect(refused?.details.entry.id).toBe(item.id);
    const backup = await backedUp();
    expect(backup.status).toBe(409);
    expect(backup.error?.error).toMatchObject({
      message: refused!.message,
      details: refused!.details,
    });
    await expectMatchesSchema("POST", "/backups", 409, backup.error);
    const concern = (await attentionOf(server)).find(
      (held) => held.kind === "backup" && held.reference === "run",
    );
    expect(concern?.description).toContain(
      `Set the bulk request limit to at least ${String(refused!.details.least_value)}`,
    );
    expect(concern?.settings).toEqual([refused!.details.setting!]);

    await limitedTo(refused!.details.least_value!);
    const again = await backedUp();
    expect(again.ok, JSON.stringify(again.error)).toBe(true);
  });
});
