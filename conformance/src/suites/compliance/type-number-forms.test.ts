import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse, TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  getOwnerClient,
  trackItem,
  trackKey,
  trackType,
} from "../../utils/setup.js";
import { editLineFile, itemsArchive } from "../../utils/archive.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "type-number-forms",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

// Bodies are written as text throughout: `JSON.stringify` writes `5.0` as `5`.
// A replacement names the revision it was read at, spliced into the text.
async function send<T = Record<string, unknown>>(
  as: MarfaClient,
  method: "POST" | "PUT",
  path: string,
  body: string,
): Promise<ApiResponse<T>> {
  if (method === "PUT") {
    const read = await client.getType(path.slice("/types/".length));
    const { revision } = read.data as { revision: string };
    body = `{"revision":${JSON.stringify(revision)},${body.slice(1)}`;
  }
  return as.rawRequest<T>(path, {
    method,
    body,
    headers: { "Content-Type": "application/json" },
  });
}

// Fresh per call, so a retried test meets nothing its first run registered.
const fresh = () => randomUUID().slice(0, 8);

function named(label: string): string {
  return `user.numbers-${label}-${ctx.runId}-${fresh()}`;
}

async function register(id: string, body: string, parent?: string) {
  const res = await send(client, "POST", "/types", body);
  if (res.ok) trackType(ctx, id, client, parent);
  return res;
}

async function key(
  label: string,
  type_permissions: Record<string, "write">,
  metadata: boolean,
): Promise<MarfaClient> {
  const made = await client.createKey({
    label: `type-number-forms-${label}`,
    source: `${ctx.source}-type-number-forms-${label}-${fresh()}`,
    permissions: [],
    metadata_permissions: metadata ? { types: "write" } : {},
    type_permissions,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackKey(ctx, made.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
}

interface Numbers {
  bound: string;
  low: string;
  kept: string;
  column: string;
}

const STORED: Numbers = {
  bound: "5.0",
  low: "15e-1",
  kept: "5.0",
  column: "5.0",
};
const REWRITTEN: Numbers = { bound: "5", low: "1.5", kept: "5", column: "5" };

function gauge(id: string, n: Numbers, added = ""): string {
  return `{"id":"${id}","label":"Gauge",
    "fields":{"w":{"type":"number","minimum":${n.low},"maximum":${n.bound}}${added}},
    "version_policy":{"max_versions":${n.kept}},
    "tables":{"lines":{"columns":{"n":{"type":"number","maximum":${n.column}}}}}}`;
}

describe("a number in a type definition", () => {
  it("is unchanged however it is written, to a key without schema.write", async () => {
    const id = named("evolve");
    expect((await register(id, gauge(id, STORED))).status).toBe(201);
    const connector = await key("connector", { [id]: "write" }, true);
    const added = `,"note":{"type":"string"}`;

    const other = { bound: "6", low: "1.5", kept: "6", column: "5.5" };
    const refused = await send(
      connector,
      "PUT",
      `/types/${id}`,
      gauge(id, other, added),
    );
    expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    expect(refused.error?.error.details?.changes).toEqual([
      "fields.w",
      "tables.lines.columns.n",
      "version_policy",
    ]);

    const taken = await send(
      connector,
      "PUT",
      `/types/${id}`,
      gauge(id, REWRITTEN, added),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("is unchanged when sent back as a read writes it, past the whole numbers a float holds exactly", async () => {
    const id = named("large");
    const large = (maximum: string, added = "") =>
      `{"id":"${id}","fields":{"w":{"type":"number","maximum":${maximum}}${added}}}`;
    expect((await register(id, large("1.2345678901234567e18"))).status).toBe(
      201,
    );
    // The text, since parsing it would hide how the number is written.
    const read = await fetch(`${apiUrl}/types/${id}`, {
      headers: { Authorization: `Bearer ${apiKey}` },
    });
    expect(await read.text()).toContain(`"maximum":1234567890123456800`);
    const connector = await key("large", { [id]: "write" }, true);
    const added = `,"note":{"type":"string"}`;

    const refused = await send(
      connector,
      "PUT",
      `/types/${id}`,
      large("1234567890123457000", added),
    );
    expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    expect(refused.error?.error.details?.changes).toEqual(["fields.w"]);

    const taken = await send(
      connector,
      "PUT",
      `/types/${id}`,
      large("1234567890123456800", added),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("keeps its stored form when a replacement writes the same value, so the revision stays", async () => {
    const id = named("kept");
    expect((await register(id, gauge(id, STORED))).status).toBe(201);
    const read = await client.getType(id);
    const revision = (read.data as { revision?: string }).revision;
    expect(revision).toBeTruthy();

    const same = await send<{ revision: string }>(
      client,
      "PUT",
      `/types/${id}`,
      gauge(id, REWRITTEN),
    );
    expect(same.status, JSON.stringify(same.error)).toBe(200);
    expect(same.data.revision).toBe(revision);

    const changed = await send<{ revision: string }>(
      client,
      "PUT",
      `/types/${id}`,
      gauge(id, { ...REWRITTEN, bound: "6" }),
    );
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    expect(changed.data.revision).not.toBe(revision);
  });

  it("lets a subtype restate an inherited list or table that writes it another way", async () => {
    const parent = named("parent");
    const rows = (n: string) =>
      `"rows":{"type":"array","items_type":"object","items_fields":{"n":{"type":"number","maximum":${n}}}}`;
    const lines = (n: string) =>
      `"lines":{"columns":{"n":{"type":"number","maximum":${n}}}}`;
    const sizes = (n: string) =>
      `"sizes":{"type":"array","items_type":"enum","enum_values":[${n}]}`;
    const made = await register(
      parent,
      `{"id":"${parent}","fields":{${rows("5.0")},${sizes("5.0")}},"tables":{${lines("5.0")}}}`,
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);

    const child = (
      suffix: string,
      member: string,
      column: string,
      size: string,
    ) =>
      register(
        `${parent}.${suffix}`,
        `{"id":"${parent}.${suffix}","parent":"${parent}","fields":{${rows(member)},${sizes(size)}},"tables":{${lines(column)}}}`,
        parent,
      );
    for (const [suffix, member, column, size] of [
      ["member", "6", "5", "5"],
      ["column", "5", "6", "5"],
      ["size", "5", "5", "6"],
    ] as const) {
      const refused = await child(suffix, member, column, size);
      expect(refused.status, suffix).toBe(400);
      expect(refused.error?.error.code, suffix).toBe("inheritance_violation");
    }
    const restated = await child("same", "5", "5", "5");
    expect(restated.status, JSON.stringify(restated.error)).toBe(201);
  });

  it("lets a parent gain a list its subtype already writes another way", async () => {
    const parent = named("gain");
    const rows = (n: string) =>
      `"rows":{"type":"array","items_type":"object","items_fields":{"n":{"type":"number","maximum":${n}}}}`;
    const title = `"title":{"type":"string"}`;
    expect(
      (await register(parent, `{"id":"${parent}","fields":{${title}}}`)).status,
    ).toBe(201);
    const leaf = `${parent}.leaf`;
    const made = await register(
      leaf,
      `{"id":"${leaf}","parent":"${parent}","fields":{${rows("5.0")}}}`,
      parent,
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);

    const gained = await send(
      client,
      "PUT",
      `/types/${parent}`,
      `{"id":"${parent}","fields":{${title},${rows("5")}}}`,
    );
    expect(gained.status, JSON.stringify(gained.error)).toBe(200);
  });

  it("lets a key without schema.write retype an item between tables that write it another way", async () => {
    const [from, same, other] = ["from", "to-same", "to-other"].map(named);
    for (const [id, n] of [
      [from, "5.0"],
      [same, "5"],
      [other, "6"],
    ]) {
      const made = await register(
        id,
        `{"id":"${id}","fields":{"title":{"type":"string"}},"tables":{"lines":{"columns":{"n":{"type":"number","maximum":${n}}}}}}`,
      );
      expect(made.status, JSON.stringify(made.error)).toBe(201);
    }
    const created = await client.createItem({
      type: from,
      source: ctx.source,
      properties: { title: "Budget" },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const { id, version } = created.data.item;
    trackItem(ctx, id);
    const writer = await key(
      "retyper",
      { [from]: "write", [same]: "write", [other]: "write" },
      false,
    );
    const retype = (type: string) =>
      writer.updateItem(id, { type, retype: true, properties: {}, version });

    const refused = await retype(other);
    expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    expect(refused.error?.error.details?.changes).toEqual([
      "tables.lines.columns.n",
    ]);
    const taken = await retype(same);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("is applied as the whole number it is when written with a fraction of zero, as a limit and as a version", async () => {
    const id = named("whole");
    const made = await register(
      id,
      `{"id":"${id}","version":2.0,"fields":{"title":{"type":"string","max_length":3.0},"tags":{"type":"array","items_type":"string","max_items":1.0}}}`,
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const create = (properties: Record<string, unknown>) =>
      client.createItem({ type: id, source: ctx.source, properties });

    for (const [over, path] of [
      [{ title: "four" }, "/properties/title"],
      [{ tags: ["a", "b"] }, "/properties/tags"],
    ] as const) {
      const refused = await create(over);
      expect(refused.status, path).toBe(400);
      expect(refused.error?.error.details?.errors).toEqual([
        expect.objectContaining({ path }),
      ]);
    }
    const taken = await create({ title: "two", tags: ["a"] });
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
    trackItem(ctx, taken.data.item.id);
    expect(taken.data.item.schema_version).toBe(2);
  });

  it("does not make an archived type differ from the one the instance holds", async () => {
    const id = named("restored");
    expect((await register(id, gauge(id, STORED))).status).toBe(201);
    const owner = getOwnerClient();
    const archive = (n: Numbers) =>
      editLineFile(
        itemsArchive([]),
        "instance",
        () => `{"type":${gauge(id, n).replaceAll("\n", "")}}\n`,
      );

    const differs = await owner.restoreArchive(
      archive({ ...REWRITTEN, kept: "6" }),
    );
    expect(differs.status, JSON.stringify(differs.error)).toBe(200);
    expect(differs.data).toMatchObject({ types_kept: [id], types_skipped: 0 });

    const held = await owner.restoreArchive(archive(REWRITTEN));
    expect(held.status, JSON.stringify(held.error)).toBe(200);
    expect(held.data).toMatchObject({
      types_registered: 0,
      types_skipped: 1,
      types_kept: [],
    });
  });
});
