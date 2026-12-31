import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
  trackType,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "type-write-back",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

type Definition = Record<string, any>;

const fresh = () => `back${randomUUID().slice(0, 8)}`;

async function register(definition: Definition): Promise<void> {
  const made = await client.registerType(definition as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackType(ctx, definition.id, client);
}

async function read(id: string): Promise<Definition> {
  const answer = await client.getType(id);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data as Definition;
}

async function own(id: string): Promise<Definition> {
  const listed = await client.listTypes();
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  const found = listed.data.data.find((type) => type.id === id);
  expect(found, `${id} is listed`).toBeDefined();
  return found as Definition;
}

async function writeBack(
  id: string,
  change: (definition: Definition) => void = () => {},
  by: MarfaClient = client,
): Promise<void> {
  const definition = await read(id);
  change(definition);
  const replaced = await by.replaceType(id, definition as never);
  expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
}

const WORDS = [
  { value: "todo", group: "not_started", description: "Not begun." },
  { value: "done", group: "completed" },
];

const TOP_FIELDS = {
  title: { type: "string", required: true, description: "What it is." },
  due_at: { type: "datetime", label: "Deadline" },
  score: { type: "number", minimum: 0, maximum: 10 },
  hidden: { type: "string", searchable: false },
  tags: { type: "array", items_type: "enum", enum_values: ["a", "b"] },
  people: {
    type: "array",
    items_type: "object",
    items_fields: { full_name: { type: "string" } },
  },
  stage: { type: "status", status_values: WORDS },
};

const POLICIES = {
  version_policy: { recent_days: 5, max_versions: 40 },
  retention_policy: { feed_days: 30 },
  merge_policy: {
    fields: { title: "keep_both_copies", due_at: "last_writer_wins" },
    default: "keep_both_copies",
  },
};

function install(
  name: string,
  minor: number,
  top: Definition,
  below: Definition,
) {
  return client.rawRequest("/plugins", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      format: 1,
      name,
      title: "Things",
      description: "Things to keep.",
      mark: "lucide:box",
      maker: "Marfa",
      marfa: "0.0.1",
      version: `1.${String(minor)}.0`,
      types: [
        { id: `${name}.thing`, description: "A thing.", ...top },
        {
          id: `${name}.thing.part`,
          parent: `${name}.thing`,
          description: "A part.",
          ...below,
        },
      ],
      edge_types: [],
    }),
  });
}

async function installs(
  name: string,
  minor: number,
  top: Definition,
  below: Definition,
): Promise<void> {
  const sent = await install(name, minor, top, below);
  expect(sent.status, JSON.stringify(sent.error)).toBe(minor === 0 ? 201 : 200);
  if (minor === 0) {
    trackType(ctx, `${name}.thing`, client);
    trackType(ctx, `${name}.thing.part`, client);
  }
}

describe("a type written back as it was read", () => {
  it("lets its plugin's newer version install after a label changed", async () => {
    const name = fresh();
    const part = `${name}.thing.part`;
    const below = { fields: { size: { type: "integer" } } };
    await installs(name, 0, { fields: TOP_FIELDS, ...POLICIES }, below);

    await writeBack(part, (definition) => {
      definition.label = "Piece";
    });
    expect((await read(part)).label).toBe("Piece");
    expect(Object.keys((await own(part)).fields)).toEqual(["size"]);

    await installs(
      name,
      1,
      { fields: TOP_FIELDS, ...POLICIES },
      { fields: { ...below.fields, note: { type: "string" } } },
    );
    expect((await read(part)).fields.note.type).toBe("string");

    const refused = await install(
      name,
      2,
      { fields: TOP_FIELDS, ...POLICIES },
      { fields: { note: { type: "string" } } },
    );
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("plugin_narrows");
    expect(refused.error?.error.details?.changes).toEqual([
      expect.objectContaining({ type: part, path: "fields.size" }),
    ]);
  });

  it("stores no inherited field or policy member, and reads the same", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS, ...POLICIES });
    await register({
      id: child,
      parent: top,
      fields: { size: { type: "integer" } },
    });
    const before = await read(child);
    await writeBack(child);

    expect(await read(child)).toEqual(before);
    const stored = await own(child);
    expect(Object.keys(stored.fields)).toEqual(["size"]);
    for (const policy of Object.keys(POLICIES)) {
      expect(stored).not.toHaveProperty(policy);
    }
  });

  it("keeps the order of a type's own fields when it leaves an inherited one out", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: { title: { type: "string" } } });
    await register({
      id: child,
      parent: top,
      fields: {
        title: { type: "string" },
        first: { type: "string" },
        second: { type: "string" },
        third: { type: "string" },
      },
    });

    expect(Object.keys((await own(child)).fields)).toEqual([
      "first",
      "second",
      "third",
    ]);
  });

  it("stores an inherited field that differs, and follows the parent again once it is sent as inherited", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS });
    await register({ id: child, parent: top, fields: {} });

    await writeBack(child, (definition) => {
      definition.fields.score.maximum = 5;
      definition.fields.title.description = "The part's name.";
      definition.fields.due_at.label = "Due";
      definition.fields.hidden.required = true;
    });
    const stored = (await own(child)).fields;
    expect(Object.keys(stored).sort()).toEqual([
      "due_at",
      "hidden",
      "score",
      "title",
    ]);
    expect(stored.score.maximum).toBe(5);

    const inherited = (await read(top)).fields;
    await writeBack(child, (definition) => {
      definition.fields = inherited;
    });
    expect((await own(child)).fields).toEqual({});
    await writeBack(top, (definition) => {
      definition.fields.score.maximum = 20;
    });
    expect((await read(child)).fields.score.maximum).toBe(20);
  });

  it("judges a field by what it means: a default left out or written, and members in any order", async () => {
    const top = `user.${fresh()}`;
    await register({ id: top, fields: TOP_FIELDS });
    const child = `${top}.child`;
    await register({
      id: child,
      parent: top,
      fields: {
        score: {
          maximum: 10,
          minimum: 0,
          searchable: true,
          required: false,
          type: "number",
        },
        due_at: { type: "datetime" },
        title: { type: "string", required: true },
      },
      required: ["title"],
    });
    // The witness: a title without the parent's description differs, so it is stored.
    expect(Object.keys((await own(child)).fields)).toEqual(["title"]);
  });

  it("stores only the policy members that differ", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS, ...POLICIES });
    await register({ id: child, parent: top, fields: {} });
    await writeBack(child, (definition) => {
      definition.version_policy.max_versions = 50;
      definition.retention_policy.feed_days = null;
      definition.merge_policy.fields.title = "last_writer_wins";
    });
    const stored = await own(child);
    expect(stored.version_policy).toEqual({ max_versions: 50 });
    expect(stored.retention_policy).toEqual({ feed_days: null });
    expect(stored.merge_policy).toEqual({
      fields: { title: "last_writer_wins" },
    });

    await writeBack(child, (definition) => {
      definition.merge_policy.default = "last_writer_wins";
      definition.merge_policy.fields.title = "keep_both_copies";
    });
    expect((await own(child)).merge_policy).toEqual({
      default: "last_writer_wins",
    });
  });

  it("compares with the nearest type above that gives the field", async () => {
    const top = `user.${fresh()}`;
    const middle = `${top}.middle`;
    const leaf = `${middle}.leaf`;
    await register({
      id: top,
      fields: TOP_FIELDS,
      version_policy: { max_versions: 40 },
    });
    await register({
      id: middle,
      parent: top,
      fields: { score: { type: "number", minimum: 0, maximum: 8 } },
      version_policy: { max_versions: 20 },
    });
    await register({ id: leaf, parent: middle, fields: {} });
    await writeBack(leaf);
    expect((await own(leaf)).fields).toEqual({});
    expect(await own(leaf)).not.toHaveProperty("version_policy");

    await writeBack(leaf, (definition) => {
      definition.version_policy.max_versions = 40;
    });
    expect((await own(leaf)).version_policy).toEqual({ max_versions: 40 });
  });

  it("keeps the values items hold under a field it does not store", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS });
    await register({
      id: child,
      parent: top,
      fields: { score: { type: "number", minimum: 0, maximum: 5 } },
    });
    const made = await client.createItem({
      type: child,
      source: ctx.source,
      properties: { title: "Kept", score: 3, stage: "todo" },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);

    const inherited = (await read(top)).fields;
    await writeBack(child, (definition) => {
      definition.fields = inherited;
    });
    expect((await own(child)).fields).toEqual({});
    const item = (await client.getItem(made.data.item.id)).data.item;
    expect(item.properties).toEqual(made.data.item.properties);
    expect(item.version).toBe(made.data.item.version);
  });

  it("asks a key without schema.write for nothing more when the read holds inherited fields items use", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS, ...POLICIES });
    await register({ id: child, parent: top, fields: {} });
    const made = await client.createItem({
      type: child,
      source: ctx.source,
      properties: { title: "Held", stage: "todo" },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const key = await client.createKey({
      label: "type-write-back-connector",
      source: `${ctx.source}-connector-${fresh()}`,
      permissions: [],
      metadata_permissions: { types: "write" },
      type_permissions: { [`${top}.*`]: "write" },
    });
    expect(key.status, JSON.stringify(key.error)).toBe(201);
    trackKey(ctx, key.data.id);
    const connector = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: key.data.key,
    });

    await writeBack(
      child,
      (definition) => {
        definition.label = "Renamed";
      },
      connector,
    );
    expect((await own(child)).fields).toEqual({});

    const changed = await read(child);
    changed.fields.score.maximum = 5;
    changed.fields.hidden.required = true;
    const refused = await connector.replaceType(child, changed as never);
    expect(refused.status).toBe(403);
    expect(refused.error?.error.details?.changes).toEqual(["fields.hidden"]);
  });

  it("still refuses a key the type schema does not define in a field that is otherwise as inherited", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS });
    await register({ id: child, parent: top, fields: {} });
    const definition = await read(child);
    definition.fields.score.colour = "red";
    const refused = await client.replaceType(child, definition as never);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_schema");
  });

  it("normalizes a candidate as it would be stored", async () => {
    const top = `user.${fresh()}`;
    const child = `${top}.child`;
    await register({ id: top, fields: TOP_FIELDS, ...POLICIES });
    const candidate = {
      id: child,
      parent: top,
      fields: {
        size: { type: "integer" },
        score: { ...TOP_FIELDS.score, maximum: 5 },
        hidden: TOP_FIELDS.hidden,
      },
      version_policy: { max_versions: 40 },
    };
    await register(candidate);
    const answer = await client.rawRequest("/types/normalize", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(candidate),
    });
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    const { type, registered_type } = answer.data as Definition;
    expect(Object.keys(type.fields).sort()).toEqual(["score", "size"]);
    expect(type).toEqual(registered_type);
  });
});

describe("a plugin's type that declares again what it inherits", () => {
  const top = {
    fields: {
      title: { type: "string", required: true },
      score: { type: "number", minimum: 0, maximum: 10 },
    },
    retention_policy: { feed_days: 30 },
  };
  const below = {
    fields: { title: top.fields.title, score: top.fields.score },
    retention_policy: { feed_days: 30 },
  };

  it("keeps the declaration when it is installed and when it is written back, and takes the next version", async () => {
    const name = fresh();
    const part = `${name}.thing.part`;
    await installs(name, 0, top, below);
    expect(Object.keys((await own(part)).fields).sort()).toEqual([
      "score",
      "title",
    ]);

    await writeBack(part, (definition) => {
      definition.label = "Piece";
    });
    const stored = await own(part);
    expect(Object.keys(stored.fields).sort()).toEqual(["score", "title"]);
    expect(stored.retention_policy).toEqual({ feed_days: 30 });

    await installs(name, 1, top, {
      ...below,
      fields: { ...below.fields, note: { type: "string" } },
      retention_policy: { feed_days: 60 },
    });
    expect((await read(part)).retention_policy).toEqual({ feed_days: 60 });
  });

  it("refuses a version that narrows it again after the owner widened it to what it inherits", async () => {
    const name = fresh();
    const part = `${name}.thing.part`;
    const narrow = {
      fields: { score: { type: "number", minimum: 0, maximum: 5 } },
    };
    await installs(name, 0, top, narrow);
    await writeBack(part, (definition) => {
      definition.fields.score.maximum = 10;
    });
    expect((await read(part)).fields.score.maximum).toBe(10);
    const refused = await install(name, 1, top, narrow);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.details?.changes).toEqual([
      expect.objectContaining({ type: part, path: "fields.score.maximum" }),
    ]);
  });

  it("keeps the declaration through a write after the plugin is removed, and installs again", async () => {
    const name = fresh();
    const part = `${name}.thing.part`;
    await installs(name, 0, top, below);
    const removed = await client.rawRequest(`/plugins/${name}`, {
      method: "DELETE",
    });
    expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
    await writeBack(part, (definition) => {
      definition.label = "Piece";
    });
    const again = await install(name, 1, top, below);
    expect(again.status, JSON.stringify(again.error)).toBe(201);
  });

  it("refuses to install the plugin again over a range its owner widened to what it inherits while it was removed", async () => {
    const name = fresh();
    const part = `${name}.thing.part`;
    const narrow = {
      fields: { score: { type: "number", minimum: 0, maximum: 5 } },
    };
    await installs(name, 0, top, narrow);
    const removed = await client.rawRequest(`/plugins/${name}`, {
      method: "DELETE",
    });
    expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
    await writeBack(part, (definition) => {
      definition.fields.score.maximum = 10;
    });
    const refused = await install(name, 1, top, narrow);
    expect(refused.status).toBe(409);
    expect((await read(part)).fields.score.maximum).toBe(10);
  });
});
