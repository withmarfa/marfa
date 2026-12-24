import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  type ArchiveItem,
  archiveLines,
  editLineFile,
  itemsArchive,
  ndjson,
} from "../../utils/archive.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import {
  connectorBundle,
  connectorKey,
  fresh,
  linkedHost,
  ownerKey,
} from "../../utils/plugin-connector.js";
import {
  cleanup,
  createTestContext,
  getOwnerClient,
  trackEdgeType,
  trackItem,
  trackType,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";

let client: MarfaClient;
let owner: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext(
    "compliance",
    "restore-definitions",
  ));
  owner = getOwnerClient();
});

afterAll(async () => {
  await cleanup(ctx);
});

type Definition = Record<string, unknown> & { id: string };

const registering = (lines: unknown[], items: ArchiveItem[] = []) =>
  editLineFile(itemsArchive(items), "instance", () => ndjson(lines));

const typed = (id: string, more: Record<string, unknown>): Definition => ({
  id,
  label: "Earlier",
  version: 1,
  fields: { title: { type: "string" } },
  ...more,
});

const errorPaths = (error: unknown) =>
  (
    (error as { error: { details?: { errors?: { path: string }[] } } }).error
      .details?.errors ?? []
  ).map((held) => held.path);

const listed = async (id: string) =>
  (await client.listTypes()).data.data.find((type) => type.id === id);

/** An id of its own for each attempt, so a retry after a commit registers anew. */
const attempt = (name: string) => {
  const id = `user.${name}_${fresh()}`;
  trackType(ctx, id);
  return id;
};

const LONG = "d".repeat(5_000);

describe("a type whose definition today's rules refuse", () => {
  it.each([
    ["a reserved field name", { fields: { read_only: { type: "string" } } }],
    ["a long description", { description: LONG }],
    ["an icon outside the pinned sets", { display_hints: { icon: "old" } }],
    [
      "a version policy past its limits",
      { version_policy: { recent_days: 9, daily_snapshot_days: 1 } },
    ],
    [
      "a status field with no words",
      { fields: { stage: { type: "status", status_values: [] } } },
    ],
    [
      "an ordering column that is not there",
      { tables: { rows: { columns: { a: { type: "date" } }, order: "b" } } },
    ],
    [
      "a column of an unregistered type",
      {
        tables: {
          rows: {
            columns: { a: { type: "item", type_constraints: ["user.gone"] } },
          },
        },
      },
    ],
  ])(
    "registers a type that breaks a registration rule as the archive holds it: %s",
    async (_, more) => {
      const id = attempt("earlier");
      const definition = typed(id, more);
      const refused = await client.registerType(definition as never);
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);

      const restored = await owner.restoreArchive(
        registering([{ type: definition }]),
      );
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({ types_registered: 1 });
      expect(await listed(id)).toMatchObject(definition);
      const again = await owner.restoreArchive(
        registering([{ type: definition }]),
      );
      expect(again.data).toMatchObject({ types_skipped: 1 });
    },
  );

  it("refuses a type no client could read, naming what is wrong, and registers nothing", async () => {
    const id = attempt("unreadable");
    const whole = typed(id, {});
    for (const [change, path] of [
      [{ label: 7 }, "/label"],
      [{ version: "1" }, "/version"],
      [{ roles: ["shelf"] }, "/roles/0"],
      [{ fields: [] }, "/fields"],
      [{ fields: { a: { type: "mystery" } } }, "/fields/a/type"],
      [{ fields: { a: {} } }, "/fields/a/type"],
      [
        { fields: { a: { type: "string", format: "mystery" } } },
        "/fields/a/format",
      ],
      [
        {
          fields: {
            a: {
              type: "status",
              status_values: [{ value: "open", group: "later" }],
            },
          },
        },
        "/fields/a/status_values/0/group",
      ],
      [{ tables: { rows: {} } }, "/tables/rows/columns"],
      [
        { tables: { rows: { columns: { "a'": { type: "date" } } } } },
        "/tables/rows/columns/a'",
      ],
      [{ merge_policy: { default: "newest_wins" } }, "/merge_policy/default"],
      [
        { display_hints: { name_from_body: "no" } },
        "/display_hints/name_from_body",
      ],
    ] as const) {
      const refused = await owner.restoreArchive(
        registering([{ type: { ...whole, ...change } }]),
      );
      expect(refused.status, path).toBe(400);
      expect(refused.error?.error.code, path).toBe("invalid_schema");
      expect(errorPaths(refused.error)).toEqual([path]);
    }
    expect((await client.getType(id)).status).toBe(404);

    // The witness: without a change the same type registers.
    const restored = await owner.restoreArchive(registering([{ type: whole }]));
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect((await client.getType(id)).status).toBe(200);
  });
});

describe("a type that holds a field of a name reserved since", () => {
  const held = async () => {
    const id = attempt("reserved");
    const items = ["mine", "yours"].map((read_only) => ({
      id: uuidv7(),
      type: id,
      source: ctx.source,
      properties: { title: "gas", read_only },
    }));
    for (const item of items) trackItem(ctx, item.id);
    const definition = typed(id, {
      fields: { title: { type: "string" }, read_only: { type: "string" } },
    });
    const restored = await owner.restoreArchive(
      registering([{ type: definition }], items),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    return { id, item: items[0]!.id };
  };

  it("answers an item's own field apart from a property of the same name, and filters by the property", async () => {
    const { id, item } = await held();
    const read = await client.getItem(item);
    expect(read.data.item).toMatchObject({
      read_only: false,
      properties: { read_only: "mine" },
    });
    const changed = await client.updateItem(item, {
      version: read.data.item.version,
      properties: { read_only: "still mine" },
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    expect(changed.data.item).toMatchObject({
      read_only: false,
      properties: { read_only: "still mine" },
    });
    const found = await client.rawRequest<{ data: { id: string }[] }>(
      `/items?type=${id}&filter=${encodeURIComponent('properties.read_only eq "still mine"')}`,
    );
    expect(found.status, JSON.stringify(found.error)).toBe(200);
    expect(found.data.data.map((one) => one.id)).toEqual([item]);
  });

  it("takes a replacement that keeps a field of a reserved name, and refuses one that adds another", async () => {
    const { id } = await held();
    const read = await client.getType(id);
    const replace = (fields: Record<string, unknown>) =>
      client.replaceType(id, {
        id,
        label: "Renamed",
        fields,
        revision: read.data.revision,
      } as never);
    const added = await replace({
      ...read.data.fields,
      occurred_at: { type: "string" },
    });
    expect(added.status).toBe(400);
    expect(added.error?.error.code).toBe("property_shadows_field");
    expect(errorPaths(added.error)).toEqual(["/fields/occurred_at"]);
    const kept = await replace({
      ...read.data.fields,
      more: { type: "integer" },
    });
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    expect(Object.keys(kept.data.fields).sort()).toEqual([
      "more",
      "read_only",
      "title",
    ]);
  });
});

describe("a type or an edge type the instance already holds", () => {
  const edgeType = (id: string, more: Record<string, unknown> = {}) => ({
    id,
    cardinality: "many-to-many",
    ...more,
  });

  const withEdges = (
    lines: unknown[],
    items: ArchiveItem[],
    edgeTypes: string[],
  ) => {
    const edges = edgeTypes.map((edge_type) => ({
      id: uuidv7(),
      from_id: items[0]!.id,
      to_id: items[1]!.id,
      edge_type,
    }));
    const archive = editLineFile(registering(lines, items), "edges", () =>
      ndjson(edges.map((edge) => ({ edge, lending_blobs: [] }))),
    );
    return { archive, edges };
  };

  const two = (type: string, properties: Record<string, unknown>) =>
    [0, 1].map(() => {
      const id = uuidv7();
      trackItem(ctx, id);
      return { id, type, source: ctx.source, properties };
    });

  it("restores the items of a type and an edge type changed since the backup, keeping and naming the instance's own", async () => {
    const type = attempt("kept");
    const edge = `user.kept_${fresh()}`;
    trackEdgeType(ctx, edge);
    const current = {
      id: type,
      label: "Now",
      fields: { size: { type: "integer" }, added: { type: "string" } },
    };
    expect((await client.registerType(current as never)).status).toBe(201);
    const held = await client.registerEdgeType(
      edgeType(edge, { description: "Now." }) as never,
    );
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    const before = await listed(type);

    const properties = { size: "large", gone: "kept" };
    const items = two(type, properties);
    const { archive, edges } = withEdges(
      [
        { type: typed(type, { fields: { size: { type: "string" } } }) },
        { edge_type: edgeType(edge) },
      ],
      items,
      [edge],
    );
    const restored = await owner.restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({
      imported: 2,
      edges_imported: 1,
      types_registered: 0,
      types_skipped: 0,
      types_kept: [type],
      edge_types_registered: 0,
      edge_types_skipped: 0,
      edge_types_kept: [edge],
    });
    await expectMatchesSchema("POST", "/restore", 200, restored.data);
    expect(await listed(type)).toEqual(before);
    const read = await client.getItem(items[0]!.id);
    expect(read.data.item.properties).toEqual(properties);
    expect((await client.getEdge(edges[0]!.id)).status).toBe(200);
  });

  it("leaves out and names an edge type whose ID Marfa ships or whose name another has, and restores its edges", async () => {
    const name = `user.cited_${fresh()}`;
    const cites = `user.cites_${fresh()}`;
    trackEdgeType(ctx, name);
    const registered = await client.registerEdgeType(edgeType(name) as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const before = (await client.listEdgeTypes()).data.data;
    const { archive, edges } = withEdges(
      [
        { edge_type: edgeType("about", { description: "The owner's." }) },
        { edge_type: edgeType(cites, { reverse_name: name }) },
      ],
      two("core.note", { title: "an end" }),
      ["about", cites],
    );
    const restored = await owner.restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({
      edge_types_registered: 0,
      edge_types_kept: ["about", cites],
      edges_imported: 2,
    });
    expect((await client.listEdgeTypes()).data.data).toEqual(before);
    for (const edge of edges) {
      const read = await client.getEdge(edge.id);
      expect(read.data.edge.edge_type).toBe(edge.edge_type);
    }
  });
});

describe("definitions on an instance of their own", () => {
  let origin: FreshServer;
  let server: FreshServer;

  beforeAll(async () => {
    [origin, server] = await Promise.all([
      bootFreshServer("restore-definitions-origin"),
      bootFreshServer("restore-definitions", {
        ...DISK_ONLY,
        MARFA_BACKUP_PATH: tempFolder("marfa-restore-definitions-"),
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      }),
    ]);
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await Promise.all([origin?.stop(), server?.stop()]);
  });

  const local = (held: FreshServer) =>
    new MarfaClient({
      baseUrl: held.apiUrl,
      controlSocket: held.controlSocket,
    });

  const bundle = (
    name: string,
    version: string,
    fields: Record<string, unknown>,
  ) => ({
    format: 1,
    name,
    title: "Tickets",
    description: "Tickets for tracking work.",
    mark: "lucide:ticket",
    maker: "Marfa",
    marfa: "0.0.1",
    version,
    types: [{ id: `common.${name}`, description: "A ticket.", fields }],
    edge_types: [],
  });

  /** The export of an instance whose plugin named a field of a name reserved since. */
  const exported = async (name: string) => {
    const installed = await local(origin).installPlugin(
      bundle(name, "1.0.0", {
        title: { type: "string" },
        earlier: { type: "string" },
      }),
    );
    expect(installed.status, JSON.stringify(installed.error)).toBe(201);
    const { client: reader } = await ownerKey(origin, []);
    const archive = await reader.exportArchive();
    expect(archive.status).toBe(200);
    return editLineFile(archive.data, "instance", (text) =>
      text
        .split("\n")
        .map((line) =>
          line.startsWith('{"type"') || line.startsWith('{"plugin"')
            ? line.replaceAll('"earlier"', '"read_only"')
            : line,
        )
        .join("\n"),
    );
  };

  it(
    "takes a plugin's newer version that drops a field of a reserved name, and refuses one that drops another field",
    async () => {
      const name = `t${fresh()}`;
      const title = { type: "string" };
      const read_only = { type: "string" };
      const restored = await local(server).restoreArchive(await exported(name));
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const { client: reader } = await ownerKey(server, []);
      const held = await reader.getType(`common.${name}`);
      expect(Object.keys(held.data.fields).sort()).toEqual([
        "read_only",
        "title",
      ]);

      const narrowed = await local(server).installPlugin(
        bundle(name, "1.1.0", { read_only }),
      );
      expect(narrowed.status).toBe(409);
      expect(narrowed.error?.error.code).toBe("plugin_narrows");
      expect(narrowed.error?.error.details?.changes).toMatchObject([
        { type: `common.${name}`, path: "fields.title" },
      ]);
      const updated = await local(server).installPlugin(
        bundle(name, "1.1.0", { title }),
      );
      expect(updated.status, JSON.stringify(updated.error)).toBe(200);
      expect(updated.data.outcome).toBe("updated");
      const read = await reader.getType(`common.${name}`);
      expect(Object.keys(read.data.fields)).toEqual(["title"]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it("takes in strict mode a property the archive's definition of a kept type declares, and refuses one it does not", async () => {
    const id = `user.strict_${fresh()}`;
    const { client: writer } = await ownerKey(server, ["schema.write"]);
    const current = { id, fields: { title: { type: "string" } } };
    expect((await writer.registerType(current as never)).status).toBe(201);
    const strict = await local(server).rawRequest("/config", {
      method: "PATCH",
      body: { enforcement: { strict_mode: { types: [id] } } },
    });
    expect(strict.status, JSON.stringify(strict.error)).toBe(200);
    const archive = (properties: Record<string, unknown>) =>
      registering(
        [
          {
            type: typed(id, {
              fields: { title: { type: "string" }, gone: { type: "string" } },
            }),
          },
        ],
        [{ id: uuidv7(), type: id, source: "strict", properties }],
      );
    const refused = await local(server).restoreArchive(
      archive({ gone: "kept", stray: "x" }),
    );
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(errorPaths(refused.error)).toEqual(["/properties/stray"]);

    const restored = await local(server).restoreArchive(
      archive({ gone: "kept" }),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({ imported: 1, types_kept: [id] });
  });

  it("restores from a backup, in strict mode, an item whose type has lost a field it sets, and refuses it in an archive the caller sends, saying that turning strict mode off is the way round", async () => {
    const id = `user.outgrown_${fresh()}`;
    const { client: writer } = await ownerKey(server, [
      "schema.write",
      "items.purge",
    ]);
    const shape = (...names: string[]) => ({
      id,
      fields: Object.fromEntries(
        names.map((name) => [name, { type: "string" }]),
      ),
    });
    const strictOn = async (types: string[]) => {
      const set = await local(server).rawRequest("/config", {
        method: "PATCH",
        body: { enforcement: { strict_mode: { types } } },
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
    };
    const made = await writer.registerType(shape("title", "gone") as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const properties = { title: "Kept", gone: "with it" };
    const item = await writer.createItem({ type: id, properties });
    expect(item.status, JSON.stringify(item.error)).toBe(201);
    const { id: item_id } = item.data.item;
    const replaced = await writer.replaceType(id, shape("title"), true);
    expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
    await strictOn([id]);
    const ran = await local(server).runBackup();
    expect(ran.status, JSON.stringify(ran.error)).toBe(200);
    const { instance_id, name } = ran.data.backup;
    const archive = (await writer.exportArchive()).data;
    const purge = async () => {
      expect((await writer.deleteItem(item_id)).status).toBe(200);
      expect((await writer.purgeItem(item_id)).status).toBe(200);
    };

    await purge();
    const refused = await local(server).restoreArchive(archive);
    expect(refused.status, JSON.stringify(refused.data)).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(refused.error?.error.message).toContain("turn strict mode off");
    expect((await writer.getItem(item_id)).status).toBe(404);

    const restored = await local(server).restoreBackup(instance_id, name);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({ imported: 1 });
    expect((await writer.getItem(item_id)).data.item.properties).toEqual(
      properties,
    );

    await purge();
    await strictOn([]);
    const sent = await local(server).restoreArchive(archive);
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    expect(sent.data).toMatchObject({ imported: 1 });
  });

  it("keeps the record of a plugin whose bundle an install now refuses, on a new instance and on the one that wrote it", async () => {
    const name = `t${fresh()}`;
    const archive = editLineFile(await exported(name), "instance", (text) =>
      text.replaceAll('"A ticket."', JSON.stringify(LONG)),
    );
    const line = archiveLines<{ plugin?: { name: string; bundle: object } }>(
      archive,
      "instance",
    ).find((held) => held.plugin?.name === name)!.plugin!;
    const refused = await local(server).installPlugin(line.bundle);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("property_shadows_field");

    const restored = await local(server).restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({ plugins_added: 1 });
    const read = await local(server).getPlugin(name);
    expect(read.data).toMatchObject({
      version: "1.0.0",
      types: [`common.${name}`],
    });
    const { client: reader } = await ownerKey(server, []);
    const again = await reader.exportArchive();
    expect(
      archiveLines<{ plugin?: { name: string } }>(again.data, "instance").find(
        (held) => held.plugin?.name === name,
      )?.plugin,
    ).toEqual(line);

    const same = await local(origin).restoreArchive(archive);
    expect(same.status, JSON.stringify(same.error)).toBe(200);
    expect(same.data).toMatchObject({
      plugins_added: 0,
      types_kept: expect.arrayContaining([`common.${name}`]),
    });
  });

  it("leaves out an archived item whose link another item of the archive has, and names both", async () => {
    const id = `user.book_${fresh()}`;
    const { client: writer } = await ownerKey(server, [
      "schema.write",
      "items.purge",
    ]);
    const fields = {
      title: { type: "string" },
      isbn: { type: "string" },
    } as const;
    expect((await writer.registerType({ id, fields })).status).toBe(201);
    const book = async (title: string, isbn: string) => {
      const properties = { title, isbn };
      const made = await writer.createItem({ type: id, properties });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item.id;
    };
    const [first, second, other] = [
      await book("first", "1"),
      await book("second", "1"),
      await book("other", "2"),
    ];
    const archive = (await writer.exportArchive({ type: id })).data;
    for (const gone of [first, second, other]) {
      expect((await writer.deleteItem(gone)).status).toBe(200);
      expect((await writer.purgeItem(gone)).ok).toBe(true);
    }
    const gained = await writer.replaceType(id, {
      id,
      fields,
      link_field: "isbn",
    });
    expect(gained.status, JSON.stringify(gained.error)).toBe(200);
    // Another item on the instance has this link, so it is no repeat within the archive.
    const holder = await book("holder", "2");

    const restored = await local(server).restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    await expectMatchesSchema("POST", "/restore", 200, restored.data);
    const [kept, left] =
      (await writer.getItem(first)).status === 200
        ? [first, second]
        : [second, first];
    expect((await writer.getItem(kept)).status).toBe(200);
    expect((await writer.getItem(left)).status).toBe(404);
    expect((await writer.getItem(other)).status).toBe(404);
    expect((await writer.getItem(holder)).status).toBe(200);
    expect(restored.data).toMatchObject({
      imported: 1,
      duplicates: 1,
      links_taken: [{ item_id: left, held_by: kept }],
    });

    // The item that has the link is a duplicate now, and still one of the archive's.
    const again = await local(server).restoreArchive(archive);
    expect(again.data).toMatchObject({
      imported: 0,
      duplicates: 2,
      links_taken: [{ item_id: left, held_by: kept }],
    });
  });

  describe("with a connector", () => {
    it.each([
      ["the same definition", {}],
      ["another definition", { mine: { type: "string" } }],
    ])(
      "restores a backup whose plugin's type the owner has made their own since, with %s, and the connector's key does not write it",
      async (_, more) => {
        const part = fresh();
        const name = `own-${part}`;
        const held = connectorBundle(name, `own${part}`, `own${part}`);
        const type = held.types[0]!.id as string;
        const { client: writer } = await ownerKey(server, [
          "schema.write",
          "connectors.manage",
          "items.purge",
        ]);
        expect((await writer.installPlugin(held)).status).toBe(201);
        const note = await writer.createItem({
          type: "core.note",
          properties: { title: "kept" },
        });
        const archive = (await writer.exportArchive()).data;
        expect((await writer.removePlugin(name)).status).toBe(200);
        expect((await writer.deleteType(type)).status).toBe(200);
        const own = await writer.registerType({
          id: type,
          description: "An entry a service holds.",
          fields: { note: { type: "string" }, ...more },
        } as never);
        expect(own.status, JSON.stringify(own.error)).toBe(201);
        const mine = await writer.createItem({
          type,
          properties: { note: "the owner's" },
        });
        expect(mine.status, JSON.stringify(mine.error)).toBe(201);
        const lost = note.data.item.id;
        expect((await writer.deleteItem(lost)).status).toBe(200);
        expect((await writer.purgeItem(lost)).ok).toBe(true);

        const restored = await local(server).restoreArchive(archive);
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
        expect(restored.data).toMatchObject({ plugins_added: 1 });
        expect((await writer.getItem(lost)).status).toBe(200);
        const host = await linkedHost(server, `own ${part}`);
        const minted = async () => {
          const assigned = await writer.assignConnector(name, host.id);
          expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
          return (await connectorKey(server, host, name)).client;
        };
        const read = await (await minted()).getItem(mine.data.item.id);
        expect(read.status).toBe(403);
        expect(read.error?.error.code).toBe("type_not_permitted");

        // The witness: once the plugin brings the type again, its key reads the item.
        expect((await writer.removePlugin(name)).status).toBe(200);
        expect((await writer.deleteType(type, true)).status).toBe(200);
        expect((await writer.installPlugin(held)).status).toBe(201);
        const again = await (await minted()).getItem(mine.data.item.id);
        expect(again.status).toBe(200);
      },
      FRESH_SERVER_TIMEOUT_MS,
    );

    const target = async () => {
      const id = `user.target_${fresh()}`;
      const { client: writer } = await ownerKey(origin, ["schema.write"]);
      const registered = await writer.registerType({
        id,
        fields: { note: { type: "string" } },
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
      return { id, writer };
    };

    const connected = async (target_type: string) => {
      const part = fresh();
      const name = `feed-${part}`;
      const held = connectorBundle(name, `feed${part}`, `feed${part}`);
      const installed = await local(origin).installPlugin(held);
      expect(installed.status, JSON.stringify(installed.error)).toBe(201);
      const saved = await local(origin).saveConnectorMapping(name, {
        version: 0,
        kinds: { entry: { target_type } },
      });
      expect(saved.status, JSON.stringify(saved.error)).toBe(200);
      return { name, held };
    };

    /** The origin's archive with only the lines of these plugins, types and mappings. */
    const only = async (named: string[]) => {
      const { client: reader } = await ownerKey(origin, ["connectors.manage"]);
      const archive = await reader.exportArchive();
      expect(archive.status).toBe(200);
      return editLineFile(archive.data, "instance", (text) =>
        text
          .split("\n")
          .filter((line) => named.some((name) => line.includes(name)))
          .map((line) => `${line}\n`)
          .join(""),
      );
    };

    it("restores a mapping whose target gained a required field or was deleted since it was saved", async () => {
      const grown = await target();
      const deleted = await target();
      const onto = [await connected(grown.id), await connected(deleted.id)];
      const replaced = await grown.writer.replaceType(grown.id, {
        id: grown.id,
        fields: {
          note: { type: "string" },
          owner: { type: "string", required: true },
        },
      });
      expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
      const gone = await deleted.writer.deleteType(deleted.id, true);
      expect(gone.status, JSON.stringify(gone.error)).toBe(200);

      const archive = await only([
        grown.id,
        ...onto.flatMap(({ name, held }) => [
          name,
          held.types[0]!.id as string,
        ]),
      ]);
      const restored = await local(server).restoreArchive(archive);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({ connector_mappings_added: 2 });
      for (const [at, id] of [grown.id, deleted.id].entries()) {
        const name = onto[at]!.name;
        const read = await local(server).getConnectorMapping(name);
        expect(read.data.kinds.entry).toMatchObject({ target_type: id });
        // The witness: the owner's next save of the same mapping is judged.
        const saved = await local(server).saveConnectorMapping(name, {
          version: read.data.version,
          kinds: read.data.kinds,
        });
        expect(saved.status, JSON.stringify(saved.data)).toBe(400);
      }
    });

    it("leaves out the mapping of a plugin whose version on the instance has no connector", async () => {
      const { id } = await target();
      const { name, held } = await connected(id);
      const { connector: _, ...without } = held;
      const earlier = await local(server).installPlugin({
        ...without,
        version: "0.9.0",
      });
      expect(earlier.status, JSON.stringify(earlier.error)).toBe(201);
      const restored = await local(server).restoreArchive(
        await only([id, name, held.types[0]!.id as string]),
      );
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({
        plugins_skipped: 1,
        connector_mappings_added: 0,
        connector_mappings_skipped: 1,
      });
      const read = await local(server).getPlugin(name);
      expect(read.data).toMatchObject({ version: "0.9.0", connector: null });
    });

    it("refuses a plugin line whose connector would write more than an install lets it, naming each fault", async () => {
      const part = fresh();
      const name = `reach-${part}`;
      const owned = `user.owned_${part}`;
      const held = connectorBundle(name, `reach${part}`, `reach${part}`);
      const connector = held.connector as Record<string, unknown>;
      const kinds = (type: string) => [
        { name: "entry", type, direction: "in" },
      ];
      const restoring = (more: Record<string, unknown>) =>
        local(server).restoreArchive(
          editLineFile(
            itemsArchive([], [], [], (manifest) => ({
              ...manifest,
              version: 2,
              plugin_count: 1,
              app_vendor_count: 0,
            })),
            "instance",
            () =>
              ndjson([
                {
                  plugin: {
                    name,
                    version: held.version,
                    bundle: { ...held, ...more },
                    edge_types: [],
                    fingerprint: "ab".repeat(32),
                    installed_at: "2026-11-01T10:00:00.000Z",
                    installed_by: null,
                    updated_at: "2026-11-01T10:00:00.000Z",
                  },
                },
              ]),
          ),
        );
      const type = held.types[0]!;
      for (const [more, path] of [
        [{ types: [{ ...type, id: "core.note" }] }, "/types"],
        [{ types: [{ ...type, id: owned }] }, "/types"],
        [{ types: [{ fields: {} }] }, "/types/0/id"],
        [{ edge_types: "none" }, "/edge_types"],
        [
          { connector: { ...connector, source: "connector-host:x" } },
          "/connector/source",
        ],
        [
          { connector: { ...connector, kinds: kinds("core.note") } },
          "/connector/kinds/0/type",
        ],
        ...["*", "common.*"].map(
          (id) =>
            [
              {
                types: [{ ...type, id }],
                connector: { ...connector, kinds: kinds(id) },
              },
              "/connector/kinds/0/type",
            ] as const,
        ),
        [
          { connector: { ...connector, edge_types: ["user.mine"] } },
          "/connector/edge_types/0",
        ],
        [{ connector: { ...connector, kinds: "none" } }, "/connector"],
        [{ connector: { ...connector, settings: [{}] } }, "/connector"],
        [{ connector: "none" }, "/connector"],
      ] as const) {
        const refused = await restoring(more);
        const said = JSON.stringify(more);
        expect(refused.status, said).toBe(400);
        expect(refused.error?.error.code, said).toBe("validation_error");
        expect(refused.error?.error.details, said).toMatchObject({
          entry: "instance.ndjson.gz",
          line: 1,
          name,
        });
        expect(errorPaths(refused.error), said).toContain(path);
        expect((await local(server).getPlugin(name)).status).toBe(404);
      }
      // The witness: the line as an install takes it restores.
      const restored = await restoring({});
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect((await local(server).getPlugin(name)).status).toBe(200);
    });
  });
});
