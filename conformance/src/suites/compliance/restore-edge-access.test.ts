import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import type { MarfaClient } from "../../client/api.js";
import { editLineFile, itemsArchive, ndjson } from "../../utils/archive.js";
import { fresh, local } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY, everythingClient } from "../../utils/own-blob-server.js";
import { signedInApp } from "../../utils/signed-in.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Boots a server of its own: a restore holds every write, and backups are the instance's.
let server: FreshServer;
let owner: MarfaClient;
/** An owner's sign-in without app.*, for what a restore can ask. */
const WITHOUT_APPS =
  "*:write edge.*:write metadata:write schema.write connectors.manage config.manage blobs.manage backups.manage";
const NOTES_ONLY = "core.note:write edge.*:write backups.manage";

beforeAll(async () => {
  server = await bootFreshServer("restore-edge-access", {
    ...DISK_ONLY,
    MARFA_BACKUP_PATH: tempFolder("marfa-restore-edges-"),
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
  });
  owner = await everythingClient(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(() => server?.stop(), FRESH_SERVER_TIMEOUT_MS);

const app = (scope: string) => signedInApp(server, scope);

async function make(
  client: MarfaClient,
  type: string,
  properties: Record<string, unknown>,
): Promise<string> {
  const made = await client.createItem({ type, properties });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

const task = (title = "The owner's task") =>
  make(owner, "core.task", { title });
const noteOf = (client: MarfaClient) =>
  make(client, "core.note", { title: "The app's note" });

interface Drawn {
  from_id: string;
  to_id: string;
  edge_type: string;
}

function archiveOf(
  edges: Drawn[],
  items: { id: string; type: string }[] = [],
  registered: Record<string, unknown>[] = [],
): Uint8Array {
  const carried = editLineFile(
    itemsArchive(
      items.map((item) => ({
        ...item,
        source: "restore-edges",
        properties: { title: item.id },
      })),
    ),
    "edges",
    () => ndjson(edges.map((edge) => ({ edge: { id: uuidv7(), ...edge } }))),
  );
  return editLineFile(carried, "instance", () =>
    ndjson(registered.map((edge_type) => ({ edge_type }))),
  );
}

async function restored(client: MarfaClient, archive: Uint8Array) {
  const answer = await client.restoreArchive(archive);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  const { edges_imported, edges_skipped_reasons } = answer.data;
  return { edges_imported, edges_skipped_reasons };
}

const kindOf = (cascade_on_delete = "cascade") => ({
  id: `takes-${fresh()}`,
  label: "Takes",
  reverse_label: "Taken",
  description: "Holds one item to another.",
  cardinality: "many-to-many" as const,
  from_type_constraints: ["*"],
  to_type_constraints: ["*"],
  cascade_on_delete,
  property_schema: {},
});

/** What `cascade_on_delete` can say of an edge that takes one end with the other, and the end it takes. */
const TAKES = [
  ["cascade", "to"],
  ["with-hosts", "from"],
] as const;

const taking = (
  end: "from" | "to",
  taken: string,
  other: string,
  edge_type: string,
): Drawn =>
  end === "to"
    ? { from_id: other, to_id: taken, edge_type }
    : { from_id: taken, to_id: other, edge_type };

const skipped = (code: string) => ({
  edges_imported: 0,
  edges_skipped_reasons: { [code]: 1 },
});
const drawn = { edges_imported: 1, edges_skipped_reasons: {} };

const hidden = { item_not_found: 1 };

async function registeredKinds(): Promise<string[]> {
  return (await owner.listEdgeTypes()).data.data.map((kind) => kind.id);
}

async function purge(id: string): Promise<void> {
  expect((await owner.deleteItem(id)).status).toBe(200);
  expect((await owner.purgeItem(id)).status).toBe(200);
}

async function backedUp(): Promise<{ instance_id: string; name: string }> {
  const ran = await owner.runBackup();
  expect(ran.status, JSON.stringify(ran.error)).toBe(200);
  return ran.data.backup;
}

async function draw(line: Drawn, client = owner): Promise<string> {
  const made = await client.createEdge(line);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.edge.id;
}

async function register(kind: { id: string }): Promise<void> {
  const made = await owner.registerEdgeType(kind as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
}

async function unregister(id: string): Promise<void> {
  expect((await owner.deleteEdgeType(id, true)).status).toBe(200);
}

async function stateOf(id: string): Promise<string> {
  const read = await owner.getItem(id, "any");
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.item.state;
}

describe("an edge a restore reads onto an item it did not write", () => {
  it("is skipped under the code POST /edges answers the caller, and is drawn for a caller POST /edges admits", async () => {
    const reader = "core.task:read core.bookmark:read";
    const bookmark = () =>
      make(owner, "core.bookmark", { url: "https://example.com/" });
    const cases: {
      scope: string;
      edge: (mine: string) => Promise<Drawn>;
      code: string;
    }[] = [
      {
        scope: NOTES_ONLY,
        edge: async (mine) => ({
          from_id: mine,
          to_id: await task(),
          edge_type: "references",
        }),
        code: "item_not_found",
      },
      {
        scope: NOTES_ONLY,
        edge: async (mine) => ({
          from_id: await bookmark(),
          to_id: mine,
          edge_type: "comments-on",
        }),
        code: "item_not_found",
      },
      {
        scope: `${reader} ${NOTES_ONLY}`,
        edge: async (mine) => ({
          from_id: await bookmark(),
          to_id: mine,
          edge_type: "comments-on",
        }),
        code: "type_not_permitted",
      },
      {
        scope: `${reader} ${NOTES_ONLY}`,
        edge: async (mine) => ({
          from_id: mine,
          to_id: await task(),
          edge_type: "parent-of",
        }),
        code: "type_not_permitted",
      },
      {
        scope: `${reader} core.note:write edge.references:write backups.manage`,
        edge: async (mine) => ({
          from_id: mine,
          to_id: await task(),
          edge_type: "parent-of",
        }),
        code: "edge_type_not_permitted",
      },
      {
        scope: NOTES_ONLY,
        edge: async (mine) => ({
          from_id: mine,
          to_id: await task(),
          edge_type: "in-folder",
        }),
        code: "invalid_properties",
      },
    ];
    const admitted = await app(
      "core.note:write core.task:write core.bookmark:write edge.*:write backups.manage",
    );
    for (const { scope, edge, code } of cases) {
      const caller = await app(scope);
      const line = await edge(await noteOf(caller));
      const posted = await caller.createEdge(line);
      expect(posted.error?.error.code, JSON.stringify(line)).toBe(code);
      expect(await restored(caller, archiveOf([line])), code).toEqual(
        skipped(code),
      );
      if (code !== "invalid_properties") {
        expect(await restored(admitted, archiveOf([line])), code).toEqual(
          drawn,
        );
      }
    }
  });

  it("takes no item to the bin that the caller may not write, where an edge the caller may draw does", async () => {
    const caller = await app(NOTES_ONLY);
    const [mine, theirs] = [await noteOf(caller), await task()];
    const line = { from_id: mine, to_id: theirs, edge_type: "parent-of" };
    expect(await restored(caller, archiveOf([line]))).toEqual(
      skipped("item_not_found"),
    );
    expect((await caller.deleteItem(mine)).status).toBe(200);
    expect(await stateOf(theirs)).toBe("active");

    const writer = await app(`core.task:write ${NOTES_ONLY}`);
    const again = { ...line, from_id: await noteOf(writer) };
    expect(await restored(writer, archiveOf([again]))).toEqual(drawn);
    expect((await writer.deleteItem(again.from_id)).status).toBe(200);
    expect(await stateOf(theirs)).toBe("trashed");
  });

  it("needs write on the to item's type for a cascading edge type the archive registers", async () => {
    const caller = await app(`core.task:read ${NOTES_ONLY}`);
    for (const [cascade, answer] of [
      ["cascade", skipped("type_not_permitted")],
      ["orphan", drawn],
    ] as const) {
      const registered = kindOf(cascade);
      const line = {
        from_id: await noteOf(caller),
        to_id: await task(),
        edge_type: registered.id,
      };
      expect(
        await restored(caller, archiveOf([line], [], [registered])),
        cascade,
      ).toEqual(answer);
    }
  });

  it("is skipped where only one end is an item the restore wrote, and a duplicate the instance kept is no item it wrote", async () => {
    const caller = await app(NOTES_ONLY);
    const theirs = await task();
    const [first, second] = [uuidv7(), uuidv7()];
    const line = { from_id: first, to_id: theirs, edge_type: "parent-of" };
    expect(
      await restored(
        caller,
        archiveOf([line], [{ id: first, type: "core.note" }]),
      ),
    ).toEqual(skipped("item_not_found"));
    expect(
      await restored(
        caller,
        archiveOf(
          [{ ...line, from_id: second }],
          [
            { id: second, type: "core.note" },
            { id: theirs, type: "core.task" },
          ],
        ),
      ),
    ).toEqual(skipped("item_not_found"));
  });
});

describe("an edge type a restore registers after its edges are stored, which takes one end with the other", () => {
  it("takes no item to the bin that the caller may only read, whose edge an earlier archive carried with its edge type unregistered", async () => {
    const reader = await app(`core.task:read ${NOTES_ONLY}`);
    const writer = await app(`core.task:write ${NOTES_ONLY}`);
    for (const [cascade, end] of TAKES) {
      for (const [caller, stored, left] of [
        [reader, skipped("type_not_permitted"), "active"],
        [writer, drawn, "trashed"],
      ] as const) {
        const registered = kindOf(cascade);
        const [mine, theirs] = [await noteOf(caller), await task()];
        const line = taking(end, theirs, mine, registered.id);
        expect(await restored(caller, archiveOf([line])), cascade).toEqual(
          stored,
        );
        const second = await caller.restoreArchive(
          archiveOf([], [], [registered]),
        );
        expect(second.data.edge_types_registered).toBe(1);
        expect((await caller.deleteItem(mine)).status).toBe(200);
        expect(await stateOf(theirs), cascade).toBe(left);
      }
    }
  });

  it("is refused where a stored edge of its ID would take an item the caller may not write, writing nothing of the archive, and registered for a caller that may", async () => {
    for (const [cascade, end] of TAKES) {
      const registered = kindOf(cascade);
      const [note, theirs] = [await noteOf(owner), await task()];
      const line = taking(end, theirs, note, registered.id);
      expect(await restored(local(server), archiveOf([line]))).toEqual(drawn);

      const carried = uuidv7();
      const archive = archiveOf(
        [],
        [{ id: carried, type: "core.note" }],
        [registered],
      );
      const caller = await app(NOTES_ONLY);
      const refused = await caller.restoreArchive(archive);
      expect(refused.status, `${cascade} ${JSON.stringify(refused.data)}`).toBe(
        403,
      );
      expect(refused.error?.error).toMatchObject({
        code: "type_not_permitted",
        details: { edge_type: registered.id },
      });
      expect(JSON.stringify(refused.error)).not.toContain("core.task");
      expect((await owner.getItem(carried)).status).toBe(404);
      expect(await registeredKinds()).not.toContain(registered.id);
      expect((await caller.deleteItem(note)).status).toBe(200);
      expect(await stateOf(theirs)).toBe("active");

      expect((await caller.restoreItem(note)).status).toBe(200);
      const writer = await app(`core.task:write ${NOTES_ONLY}`);
      const taken = await writer.restoreArchive(archive);
      expect(taken.status, JSON.stringify(taken.error)).toBe(200);
      expect(taken.data.edge_types_registered).toBe(1);
      expect((await caller.deleteItem(note)).status).toBe(200);
      expect(await stateOf(theirs), cascade).toBe("trashed");
    }
  });

  it("is left out of a backup's restore and counted, where the rest of the backup is restored", async () => {
    for (const [cascade, end] of TAKES) {
      const registered = kindOf(cascade);
      await register(registered);
      const [note, theirs] = [await noteOf(owner), await task()];
      await draw(taking(end, theirs, note, registered.id));
      const purged = await noteOf(owner);
      const backup = await backedUp();
      await purge(purged);
      await unregister(registered.id);

      const caller = await app(NOTES_ONLY);
      const kept = await caller.restoreBackup(backup.instance_id, backup.name);
      expect(kept.status, JSON.stringify(kept.error)).toBe(200);
      expect(kept.data, cascade).toMatchObject({
        imported: 1,
        edge_types_registered: 0,
      });
      expect(kept.data.edge_types_skipped_reasons).toMatchObject({
        type_not_permitted: 1,
      });
      expect(await registeredKinds()).not.toContain(registered.id);

      const writer = await app(`core.task:write ${NOTES_ONLY}`);
      const whole = await writer.restoreBackup(backup.instance_id, backup.name);
      expect(whole.data.edge_types_registered).toBe(1);
      expect(whole.data.edge_types_skipped_reasons).not.toHaveProperty(
        "type_not_permitted",
      );
    }
  });
});

describe("an edge a restore draws as before", () => {
  it("between two items it wrote, for a caller that may write neither, and between two held items for the local command", async () => {
    const caller = await app("core.note:read backups.manage");
    const [parent, child] = [uuidv7(), uuidv7()];
    const line = { from_id: parent, to_id: child, edge_type: "parent-of" };
    const items = [parent, child].map((id) => ({ id, type: "core.task" }));
    expect(await restored(caller, archiveOf([line], items))).toEqual(drawn);

    const held = {
      from_id: child,
      to_id: await task(),
      edge_type: "parent-of",
    };
    expect(await restored(caller, archiveOf([held]))).toEqual(
      skipped("item_not_found"),
    );
    expect(await restored(local(server), archiveOf([held]))).toEqual(drawn);
  });
});

describe("a backup restore's edges", () => {
  it("are drawn whatever the caller reaches, where the same edges in an archive the caller sends are skipped", async () => {
    const [held, parent, child] = [
      await task("held"),
      await task("parent"),
      await task("child"),
    ];
    await draw({ from_id: held, to_id: parent, edge_type: "parent-of" });
    await draw({ from_id: parent, to_id: child, edge_type: "parent-of" });
    const backup = await backedUp();
    const exported = await owner.exportArchive({ state: "any" });
    const restores: [
      (caller: MarfaClient) => ReturnType<MarfaClient["restoreArchive"]>,
      number,
      Record<string, number>,
    ][] = [
      [(caller) => caller.restoreArchive(exported.data), 1, hidden],
      [
        (caller) => caller.restoreBackup(backup.instance_id, backup.name),
        2,
        {},
      ],
    ];
    for (const [restore, imported, reasons] of restores) {
      await purge(child);
      await purge(parent);
      const answer = await restore(await app(NOTES_ONLY));
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      const { already_present: _, ...skips } =
        answer.data.edges_skipped_reasons;
      expect(answer.data.edges_imported).toBe(imported);
      expect(skips).toEqual(reasons);
    }
  });

  it("take no item to the bin that the caller may only read, where the edge type did not take that end in the backup, whether the backup holds the type or not", async () => {
    const reader = await app(`core.task:read ${NOTES_ONLY}`);
    const writer = await app(`core.task:write ${NOTES_ONLY}`);
    for (const [cascade, end] of TAKES) {
      const [other] = TAKES.find(([word]) => word !== cascade)!;
      for (const before of ["orphan", other, null]) {
        const stated = `${cascade} here, ${before} in the backup`;
        const now = kindOf(cascade);
        const then = { ...now, cascade_on_delete: before ?? "orphan" };
        await register(then);
        const [mine, theirs] = [await noteOf(reader), await task()];
        const line = taking(end, theirs, mine, now.id);
        const edge = await draw(line);
        if (before === null) await unregister(now.id);
        const backup = await backedUp();
        expect((await owner.deleteEdge(edge)).status).toBe(200);
        if (before !== null) await unregister(now.id);

        const restores = async (caller: MarfaClient) => {
          const answer = await caller.restoreBackup(
            backup.instance_id,
            backup.name,
          );
          expect(answer.status, JSON.stringify(answer.error)).toBe(200);
          const { already_present: _, ...skips } =
            answer.data.edges_skipped_reasons;
          return { ...answer.data, skips };
        };
        await register(now);
        const posted = await reader.createEdge(line);
        expect(posted.error?.error.code, stated).toBe("type_not_permitted");
        expect(await restores(reader), stated).toMatchObject({
          edges_imported: 0,
          skips: { type_not_permitted: 1 },
          edge_types_kept: before === null ? [] : [now.id],
        });
        expect((await reader.deleteItem(mine)).status).toBe(200);
        expect(await stateOf(theirs), stated).toBe("active");

        expect((await reader.restoreItem(mine)).status).toBe(200);
        expect(await restores(writer), stated).toMatchObject({
          edges_imported: 1,
          skips: {},
        });
        expect((await reader.deleteItem(mine)).status).toBe(200);
        expect(await stateOf(theirs), stated).toBe("trashed");
      }
    }
  });

  it("are drawn whatever the caller reaches where their edge type takes the same end in the backup and here", async () => {
    for (const [cascade, end] of TAKES) {
      const registered = kindOf(cascade);
      await register(registered);
      const [note, theirs] = [await noteOf(owner), await task()];
      const edge = await draw(taking(end, theirs, note, registered.id));
      const backup = await backedUp();
      expect((await owner.deleteEdge(edge)).status).toBe(200);
      const answer = await (
        await app(NOTES_ONLY)
      ).restoreBackup(backup.instance_id, backup.name);
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      expect(answer.data.edges_imported, cascade).toBe(1);
    }
  });

  it("come back from an app's own item for a sign-in that reaches no app's types", async () => {
    const maker = await app("content:write edge.*:write metadata.types:write");
    const pin = `app.p${fresh()}.pin`;
    const made = await maker.registerType({
      id: pin,
      label: "Pin",
      description: "A pinned note.",
      fields: { title: { type: "string" } },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const [pinned, note] = [
      await make(maker, pin, { title: "Pin" }),
      await noteOf(owner),
    ];
    const line = { from_id: pinned, to_id: note, edge_type: "references" };
    await draw(line, maker);
    const backup = await backedUp();
    await purge(note);

    const signedIn = await app(WITHOUT_APPS);
    const sent = archiveOf([line], [{ id: note, type: "core.note" }]);
    expect(await restored(signedIn, sent)).toEqual(skipped("item_not_found"));
    await purge(note);
    const answer = await signedIn.restoreBackup(
      backup.instance_id,
      backup.name,
    );
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    expect(answer.data).toMatchObject({ imported: 1, edges_imported: 1 });
  });
});
