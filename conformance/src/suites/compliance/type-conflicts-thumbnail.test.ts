import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

// The registration doors refuse a second thumbnail, so the fixture registers each type under a parent that has none and moves it below core.bookmark or core.entity while the server is stopped, as an instance registered before those types gained a thumbnail holds it.
let server: FreshServer | undefined;
let client: MarfaClient;

const PARENTS = ["core.bookmark", "core.entity"] as const;
const SHAPES = {
  another: { cover: { type: "thumbnail" } },
  text: { thumbnail: { type: "string" } },
} as const;

interface Listed {
  id: string;
  fields?: Record<string, { type?: string }>;
  conflicts?: Record<string, string>[];
}

const idOf = (shape: keyof typeof SHAPES, parent: string): string =>
  `conflict.${shape}-${parent.split(".")[1]}`;

async function listed(id: string): Promise<{ type: Listed; body: unknown }> {
  const res = await client.listTypes();
  expect(res.status).toBe(200);
  const type = (res.data.data as unknown as Listed[]).find((t) => t.id === id);
  expect(type, id).toBeDefined();
  return { type: type as Listed, body: res.data };
}

beforeAll(async () => {
  server = await bootFreshServer("type-conflicts-thumbnail");
  const arranging = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  for (const parent of PARENTS) {
    for (const shape of Object.keys(SHAPES) as (keyof typeof SHAPES)[]) {
      const id = idOf(shape, parent);
      const registered = await arranging.registerType({
        id,
        parent: "core.note",
        fields: SHAPES[shape],
      });
      expect(registered.status, id).toBe(201);
    }
  }
  await server.restart(() => {
    for (const parent of PARENTS) {
      for (const shape of Object.keys(SHAPES) as (keyof typeof SHAPES)[]) {
        const changed = withInstanceDatabase(server!.sqlitePath, (db) =>
          db
            .prepare(
              "UPDATE types SET parent = ?, definition = json_set(definition, '$.parent', ?) WHERE id = ?",
            )
            .run(parent, parent, idOf(shape, parent)),
        );
        expect(Number(changed.changes)).toBe(1);
      }
    }
  });
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe.each(PARENTS)(
  "a registered subtype of %s that declares a thumbnail of its own",
  (parent) => {
    it("lists a text field named thumbnail as a conflict with the inherited thumbnail", async () => {
      const { type, body } = await listed(idOf("text", parent));
      expect(type.conflicts).toEqual([
        {
          field: "thumbnail",
          attribute: "type",
          inherited_from: parent,
          inherited: 'type "thumbnail"',
          declared: 'type "string"',
        },
      ]);
      await expectMatchesSchema("GET", "/types", 200, body);
    });

    it("lists a second thumbnail under another name as a conflict", async () => {
      const { type, body } = await listed(idOf("another", parent));
      expect(type.conflicts).toEqual([
        {
          field: "cover",
          attribute: "thumbnail",
          inherited_from: parent,
          inherited: 'the thumbnail "thumbnail"',
          declared: 'a second thumbnail "cover"',
        },
      ]);
      await expectMatchesSchema("GET", "/types", 200, body);
    });

    it("keeps serving the items of both", async () => {
      for (const shape of Object.keys(SHAPES) as (keyof typeof SHAPES)[]) {
        const id = idOf(shape, parent);
        const properties =
          parent === "core.bookmark"
            ? { url: "https://example.com/held" }
            : { name: "Held" };
        const created = await client.createItem({ type: id, properties });
        expect(created.status, `${id}: ${JSON.stringify(created.error)}`).toBe(
          201,
        );
        const items = await client.listItems({ type: id });
        expect(items.status).toBe(200);
        expect(items.data.data).toHaveLength(1);
        const read = await client.getItem(created.data.item.id);
        expect(read.status).toBe(200);
        expect(read.data.item.type).toBe(id);
      }
    });

    it("keeps the shipped parent and a subtype that agrees free of conflicts", async () => {
      expect((await listed(parent)).type.conflicts).toBeUndefined();
    });
  },
);
