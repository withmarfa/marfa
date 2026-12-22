import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, TypeSchema } from "../../client/types.js";
import { createTestContext, cleanup, trackItem } from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "refusal-entries",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

type Entry = Record<string, unknown>;

function entriesOf(error: { error: { details?: unknown } } | undefined) {
  const details = error?.error.details as { errors?: Entry[] } | undefined;
  expect(details?.errors, JSON.stringify(error)).toBeInstanceOf(Array);
  return details?.errors ?? [];
}

function expectNamedByPath(entries: Entry[], path: string) {
  const entry = entries.find((found) => found["path"] === path);
  expect(entry, JSON.stringify(entries)).toBeDefined();
  expect(typeof entry?.["message"]).toBe("string");
  for (const each of entries) {
    expect(each, JSON.stringify(each)).not.toHaveProperty("field");
  }
}

describe("every entry of details.errors names its fault in path", () => {
  it("names a refused property in path, with its message, on an invalid_properties refusal", async () => {
    const refused = await client.createItem({
      type: "core.entity",
      source: ctx.source,
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expectNamedByPath(entriesOf(refused.error), "/properties/name");
  });

  it("names a refused type in path, with its message, on a validation_error refusal", async () => {
    const refused = await client.createItem({
      type: "Not A Type",
      source: ctx.source,
      properties: { body: "x" },
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expectNamedByPath(entriesOf(refused.error), "/type");
  });

  it("names a refused schema member in path, with its message, on an invalid_schema refusal", async () => {
    const refused = await client.registerType({
      fields: { name: { type: "string" as const } },
    } as unknown as TypeSchema);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_schema");
    expectNamedByPath(entriesOf(refused.error), "/id");
  });

  it("names each fault by a JSON pointer into the body, whatever the code, and a query parameter by its name", async () => {
    // Text bodies, so the lone surrogate and the -0 reach the server as written.
    for (const [body, path] of [
      [
        `{"type":"core.note","source":"${ctx.source}","properties":{"body":"x"},"tags":["ok",""]}`,
        "/tags/1",
      ],
      [
        `{"type":"core.note","source":"${ctx.source}","properties":{"body":"x","title":"\\ud800"}}`,
        "/properties/title",
      ],
      [
        `{"type":"core.note","source":"${ctx.source}","properties":{"body":"x"},"occurred_at":"soon"}`,
        "/occurred_at",
      ],
      [
        `{"type":"core.note","source":"${ctx.source}","properties":{"body":"x","held":-0}}`,
        "/properties/held",
      ],
    ] as const) {
      const res = await fetch(`${apiUrl}/items`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${apiKey}`,
        },
        body,
      });
      const answer = (await res.json()) as {
        error?: { details?: { errors?: Entry[] } };
      };
      expect(res.status, body).toBe(400);
      expect(
        answer.error?.details?.errors?.map((entry) => entry["path"]),
        body,
      ).toEqual([path]);
    }
    const listed = await client.rawRequest("/items?limit=many");
    expect(listed.status).toBe(400);
    expectNamedByPath(entriesOf(listed.error), "limit");
  });

  it("names a missing member of an item or edge write in an entry beside details.field", async () => {
    const note = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "x" },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    if (!note.ok) return;
    trackItem(ctx, note.data.item.id);
    for (const [path, body, field] of [
      ["/items", { source: ctx.source, properties: { body: "x" } }, "type"],
      [`/items/${note.data.item.id}`, { properties: { body: "y" } }, "version"],
      [
        "/edges",
        { from_id: note.data.item.id, edge_type: "related-to" },
        "to_id",
      ],
    ] as const) {
      const method = path.startsWith("/items/") ? "PATCH" : "POST";
      const refused = await client.rawRequest(path, { method, body });
      expect(refused.status, path).toBe(400);
      expect(refused.error?.error.code).toBe("missing_required_field");
      expect(
        (refused.error?.error.details as { field?: string } | undefined)?.field,
      ).toBe(field);
      expectNamedByPath(entriesOf(refused.error), `/${field}`);
    }
  });
});
