import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, TypeSchema } from "../../client/types.js";
import {
  createTestContext,
  cleanup,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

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
      [`/items/${note.data.item.id}/transition`, {}, "state"],
      ["/items/trash", {}, "ids"],
      ["/items/trash-named", {}, "items"],
    ] as const) {
      const method = field === "version" ? "PATCH" : "POST";
      const refused = await client.rawRequest(path, { method, body });
      expect(refused.status, path).toBe(400);
      expect(refused.error?.error.code).toBe("missing_required_field");
      expect(
        (refused.error?.error.details as { field?: string } | undefined)?.field,
      ).toBe(field);
      expectNamedByPath(entriesOf(refused.error), `/${field}`);
    }
  });

  it("names a blob_ref the credential may not read in an entry, on a create and on a bulk page's entry", async () => {
    const source = `${ctx.source}-files`;
    const minted = await client.createKey({
      label: "refusal-entries-files",
      source,
      type_permissions: { "core.file": "write", "core.note": "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const file = {
      type: "core.file",
      properties: {
        blob_ref: `sha256:${"0".repeat(63)}7`,
        mime_type: "text/plain",
        title: "a file",
      },
    };
    const refused = await writer.createItem(file);
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("blob_not_found");
    expect(refused.error?.error.details?.field).toBe("blob_ref");
    expectNamedByPath(entriesOf(refused.error), "/properties/blob_ref");

    const page = await writer.bulkItems({
      items: [{ type: "core.note", properties: { body: "kept" } }, file],
      atomic: false,
    });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    const [kept, errored] = page.data.results;
    expect(kept?.outcome).toBe("created");
    if (kept?.id) trackItem(ctx, kept.id);
    expect(errored?.outcome).toBe("errored");
    expect(errored?.error?.code).toBe("blob_not_found");
    expectNamedByPath(
      entriesOf(errored?.error && { error: errored.error }),
      "/properties/blob_ref",
    );
  });

  it("names a fault in a call of an MCP tool by a pointer into the tool's arguments", async () => {
    // Text bodies, so the digits reach the server as written.
    for (const [args, path] of [
      [
        `{"type":"core.note","properties":{"body":"x","held":9007199254740993}}`,
        "/properties/held",
      ],
      [
        `{"type":"core.note","properties":{"body":"x","deep":[1,{"a/b":-0}]}}`,
        "/properties/deep/1/a~1b",
      ],
      [`{"type":"core.note","properties":{"body":5}}`, "/properties/body"],
    ] as const) {
      const res = await fetch(new URL("/mcp", apiUrl), {
        method: "POST",
        headers: {
          Authorization: `Bearer ${apiKey}`,
          "Content-Type": "application/json",
          Accept: "application/json, text/event-stream",
        },
        body: `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"marfa_create","arguments":${args}}}`,
      });
      expect(res.status, args).toBe(200);
      const answer = (await res.json()) as {
        result: { isError?: boolean; content: { text: string }[] };
      };
      expect(answer.result.isError, args).toBe(true);
      const refused = JSON.parse(answer.result.content[0]?.text ?? "{}") as {
        error: { details?: unknown };
      };
      expect(
        entriesOf(refused).map((entry) => entry["path"]),
        args,
      ).toEqual([path]);
    }
  });
});
