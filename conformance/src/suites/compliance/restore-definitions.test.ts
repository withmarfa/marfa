import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  type ArchiveItem,
  editLineFile,
  itemsArchive,
  ndjson,
} from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { fresh, ownerKey } from "../../utils/plugin-connector.js";
import {
  cleanup,
  createTestContext,
  getOwnerClient,
  trackItem,
  trackType,
} from "../../utils/setup.js";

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

describe("a plugin's definitions", () => {
  let origin: FreshServer;
  let server: FreshServer;

  beforeAll(async () => {
    [origin, server] = await Promise.all([
      bootFreshServer("restore-definitions-origin"),
      bootFreshServer("restore-definitions"),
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
          line.startsWith('{"type"')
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
        { type: `common.${name}`, path: "fields.earlier" },
        { type: `common.${name}`, path: "fields.title" },
      ]);
      const updated = await local(server).installPlugin(
        bundle(name, "1.1.0", { title, earlier: { type: "string" } }),
      );
      expect(updated.status, JSON.stringify(updated.error)).toBe(200);
      expect(updated.data.outcome).toBe("updated");
      const read = await reader.getType(`common.${name}`);
      expect(Object.keys(read.data.fields).sort()).toEqual([
        "earlier",
        "title",
      ]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
