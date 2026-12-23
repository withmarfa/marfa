import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, TypeSchema } from "../../client/types.js";
import {
  createTestContext,
  cleanup,
  getClientFromEnv,
  trackFolder,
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

// Every step of each entry's pointer must be there in what was sent. A member
// the caller left out has only its parent there.
function expectPointsInto(
  sent: unknown,
  refused: unknown,
  path: string,
  missing = false,
) {
  const entries = entriesOf(refused as { error: { details?: unknown } });
  expect(
    entries.map((entry) => entry["path"]),
    JSON.stringify(refused),
  ).toEqual([path]);
  const steps = path
    .slice(1)
    .split("/")
    .map((step) => step.replaceAll("~1", "/").replaceAll("~0", "~"));
  let at = sent;
  for (const step of missing ? steps.slice(0, -1) : steps) {
    expect(Object.keys(Object(at)), `${path} in what was sent`).toContain(step);
    at = (at as Record<string, unknown>)[step];
  }
}

// Text bodies, so digits and a negative zero reach the server as written.
async function post(
  path: string,
  body: string,
  method = "POST",
  key = apiKey,
): Promise<{ status: number; body: string }> {
  const res = await fetch(new URL(path, apiUrl), {
    method,
    headers: {
      Authorization: `Bearer ${key}`,
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
    },
    body,
  });
  return { status: res.status, body: await res.text() };
}

async function callRaw(
  tool: string,
  args: string,
  endpoint = "/mcp",
  key = apiKey,
): Promise<{ error: { code: string; details?: unknown } }> {
  const res = await post(
    endpoint,
    `{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"${tool}","arguments":${args}}}`,
    "POST",
    key,
  );
  expect(res.status, res.body).toBe(200);
  const answer = JSON.parse(res.body) as {
    result: { isError?: boolean; content: { text: string }[] };
  };
  expect(answer.result.isError, res.body).toBe(true);
  return JSON.parse(answer.result.content[0]?.text ?? "{}");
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
      const res = await post("/items", body);
      const answer = JSON.parse(res.body) as {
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
      const refused = await callRaw("marfa_create", args);
      expect(
        entriesOf(refused).map((entry) => entry["path"]),
        args,
      ).toEqual([path]);
    }
  });

  it("points into what was sent, at every door that writes", async () => {
    const note = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "x" },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    if (!note.ok) return;
    trackItem(ctx, note.data.item.id);
    const { id, version } = note.data.item;
    const folder = await client.createFolder({ title: `${ctx.source} folder` });
    expect(folder.ok, JSON.stringify(folder.error)).toBe(true);
    if (!folder.ok) return;
    trackFolder(ctx, folder.data.item.id);
    const type = `user.refusal-entries-${ctx.runId}`;
    const made = await client.registerType({
      id: type,
      fields: { title: { type: "string" } },
      tables: { lines: { columns: { amount: { type: "number" } } } },
    } as unknown as TypeSchema);
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const ledger = await client.createItem({
      type,
      properties: { title: "Ledger" },
    });
    expect(ledger.ok, JSON.stringify(ledger.error)).toBe(true);
    if (!ledger.ok) return;
    trackItem(ctx, ledger.data.item.id);
    const held = ledger.data.item.id;

    const operations = `[{"op":"put","values":{"amount":9007199254740993}}]`;
    const action = (rest: string) => `{"filter":{"type":"core.note"},${rest}}`;
    const noteAt = `"id":"${id}","version":${version}`;
    type Door = [string, string, string, string?];
    const http: Door[] = [
      ["POST /items", `{"type":"core.note","tags":["ok",""]}`, "/tags/1"],
      ["POST /items", `{"type":"core.note","tier":"q"}`, "/tier"],
      [
        "POST /items",
        `{"properties":{"body":"x"}}`,
        "/type",
        "missing_required_field",
      ],
      [
        `PATCH /items/${id}`,
        `{"version":${version},"properties":{"":1}}`,
        "/properties/",
      ],
      [`PATCH /items/${id}`, `{"version":${version},"tier":"q"}`, "/tier"],
      [
        "POST /items/bulk",
        `{"atomic":false,"items":[{"type":"core.note"},{"type":"core.note","tags":["a",""]}]}`,
        "/items/1/tags/1",
      ],
      [
        "POST /items/bulk",
        `{"items":[{"type":"core.note"},{"type":"core.note","properties":{"":1}}]}`,
        "/items/1/properties/",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"transition","state":"gone"`),
        "/state",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"purge","confirm":"PURGE","expected_ids":[]`),
        "/expected_ids",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_tags","add":["ok",""]`),
        "/add/1",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_tags","remove":[1]`),
        "/remove",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_tier","tier":"q"`),
        "/tier",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_properties","patch":{"":1}`),
        "/patch/",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_properties","patch":{"held":-0}`),
        "/patch/held",
        "invalid_properties",
      ],
      [
        "POST /items/bulk-actions",
        action(`"action":"update_occurred_at","occurred_at":"soon"`),
        "/occurred_at",
      ],
      ["POST /items/trash", `{"ids":["x"]}`, "/ids/0", "invalid_id"],
      [
        "POST /edges",
        `{"from_id":"${id}","to_id":"${held}","edge_type":"related-to","properties":{"":1}}`,
        "/properties/",
      ],
      [
        `POST /items/${held}/tables/lines/rows`,
        `{"operations":${operations}}`,
        "/operations/0/values/amount",
      ],
      [
        `POST /items/${held}/tables/lines/groups`,
        `{"group":[{"by":"values.amount"}],"filter":"values.nothing eq 1"}`,
        "/filter",
      ],
    ];
    for (const [door, body, path, code = "validation_error"] of http) {
      const [method = "", at = ""] = door.split(" ");
      const res = await post(at, body, method);
      expect(res.status, `${door} ${body} ${res.body}`).toBe(400);
      const refused = JSON.parse(res.body) as { error: { code: string } };
      expect(refused.error.code, res.body).toBe(code);
      expectPointsInto(
        JSON.parse(body),
        refused,
        path,
        code === "missing_required_field",
      );
    }

    // A refusal of one entry of a page starts at the entry.
    const entry = { type: "core.note", tier: "q" };
    for (const atomic of [true, false]) {
      const res = await post(
        "/items/bulk",
        JSON.stringify({ atomic, items: [entry] }),
      );
      const answer = JSON.parse(res.body) as {
        error?: { details: { details: unknown } };
        results?: { error: { code: string; details: unknown } }[];
      };
      const refused = atomic
        ? {
            code: (answer.error?.details as { code?: string }).code,
            details: answer.error?.details.details,
          }
        : answer.results?.[0]?.error;
      expect(refused?.code, res.body).toBe("validation_error");
      expectPointsInto(entry, { error: refused }, "/tier");
    }

    const tools: Door[] = [
      [
        "marfa_create",
        `{"type":"core.note","tags":["."],"properties":{"body":"x"}}`,
        "/tags/0",
      ],
      [
        "marfa_create",
        `{"type":"core.note","properties":{"":1}}`,
        "/properties/",
      ],
      [
        "marfa_update",
        `{${noteAt},"properties":{"held":-0}}`,
        "/properties/held",
        "invalid_properties",
      ],
      ["marfa_update", `{${noteAt},"properties":{"":1}}`, "/properties/"],
      [
        "marfa_update",
        `{${noteAt},"clear_properties":[""]}`,
        "/clear_properties/0",
      ],
      ["marfa_update", `{${noteAt},"occurred_at":"soon"}`, "/occurred_at"],
      ["marfa_update", `{${noteAt},"add_tags":["."]}`, "/add_tags/0"],
      [
        "marfa_update",
        `{${noteAt},"add_edges":[{"edge_type":"in-folder","to_id":"${folder.data.item.id}"}]}`,
        "/add_edges/0",
        "invalid_properties",
      ],
      [
        "marfa_bulk_save",
        `{"items":[{"type":"core.note"},{"type":"core.note","tags":["."]}]}`,
        "/items/1/tags/0",
      ],
      [
        "marfa_bulk_save",
        `{"items":[{"type":"core.note","properties":{"held":-0}}]}`,
        "/items/0/properties/held",
        "invalid_properties",
      ],
      [
        "marfa_write_rows",
        `{"id":"${held}","table":"lines","operations":${operations}}`,
        "/operations/0/values/amount",
      ],
      [
        "marfa_read_rows",
        `{"id":"${held}","table":"lines","filter":"values.nothing eq 1"}`,
        "/filter",
      ],
    ];
    for (const [tool, args, path, code = "validation_error"] of tools) {
      const refused = await callRaw(
        tool,
        args,
        tool === "marfa_bulk_save" ? "/mcp/schema" : "/mcp",
      );
      expect(refused.error.code, `${tool} ${args}`).toBe(code);
      expectPointsInto(JSON.parse(args), refused, path);
    }

    const settings = `{"settings":{"trash_retention_days":-1}}`;
    const refused = await callRaw(
      "marfa_change_settings",
      settings,
      "/mcp/admin",
      getClientFromEnv().apiKey,
    );
    expect(refused.error.code, JSON.stringify(refused)).toBe(
      "validation_error",
    );
    expectPointsInto(
      JSON.parse(settings),
      refused,
      "/settings/trash_retention_days",
    );
  });
});
