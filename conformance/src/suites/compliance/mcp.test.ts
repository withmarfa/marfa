import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
  trackType,
  trackWebhook,
} from "../../utils/setup.js";
import { pollUntil } from "../../utils/wait.js";
import {
  ADMIN_TOOLS,
  ADMIN_TOOLS_BY_PERMISSION,
  adminToolsFor,
  ALL_TOOLS,
  callTool,
  connectMcp,
  EVERY_CREDENTIAL_SCHEMA_TOOLS,
  READ_TOOLS,
  SCHEMA_TOOLS,
  TRANSFER_READ_TOOLS,
  toolError,
  toolNames,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";

let ctx: TestContext;
let client: MarfaClient;
let apiUrl: string;
let apiKey: string;
let mcp: McpConnection;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "mcp",
  ));
  mcp = await connectMcp(apiUrl, apiKey);
});

afterAll(async () => {
  await mcp?.close();
  await cleanup(ctx);
});

function post(headers: Record<string, string>): Promise<Response> {
  return fetch(new URL("/mcp", apiUrl), {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
      ...headers,
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/list",
      params: {},
    }),
  });
}

async function keyWith(
  label: string,
  typePermissions: Record<string, "read" | "write">,
  reach: {
    permissions?: string[];
    metadata_permissions?: Record<string, "read" | "write">;
  } = {},
): Promise<string> {
  const minted = await client.createKey({
    label: `${ctx.source}-${label}`,
    source: `${ctx.source}-${label}`,
    permissions: reach.permissions ?? [],
    type_permissions: typePermissions,
    ...(reach.metadata_permissions !== undefined && {
      metadata_permissions: reach.metadata_permissions,
    }),
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return minted.data.key;
}

async function note(body: string): Promise<{ id: string; version: number }> {
  const made = await client.createItem({
    type: "core.note",
    properties: { body },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return { id: made.data.item.id, version: made.data.item.version };
}

async function stateOf(id: string): Promise<string | null> {
  const read = await client.getItem(id);
  return read.ok ? read.data.item.state : null;
}

async function anyStateOf(id: string): Promise<string | undefined> {
  const listed = await client.listItems({
    state: "any",
    filter: `id eq "${id}"`,
    limit: 10,
  });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data[0]?.state;
}

async function family(children: number): Promise<string> {
  const parent = await note("parent");
  for (let i = 0; i < children; i++) {
    await addChild(parent);
  }
  return parent.id;
}

async function addChild(parent: { id: string } | string): Promise<string> {
  const child = await note("child");
  const edge = await client.createEdge({
    from_id: typeof parent === "string" ? parent : parent.id,
    to_id: child.id,
    edge_type: "parent-of",
  });
  expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
  trackEdge(ctx, edge.data.edge.id);
  return child.id;
}

describe("who may call /mcp", () => {
  it("answers a request without a credential with 401 and a Bearer challenge naming the endpoint's resource metadata", async () => {
    const response = await post({});
    expect(response.status).toBe(401);
    expect(response.headers.get("www-authenticate")).toMatch(
      /^Bearer resource_metadata="https?:\/\/[^"]+\/\.well-known\/oauth-protected-resource\/mcp"$/,
    );
    const body = (await response.json()) as { error: { code: string } };
    expect(body.error.code).toBe("unauthorized");
  });

  it("refuses a request from an origin the owner did not approve with 403, where the server's own origin is served", async () => {
    const foreign = await post({
      Authorization: `Bearer ${apiKey}`,
      Origin: "https://elsewhere.example",
    });
    expect(foreign.status).toBe(403);
    const body = (await foreign.json()) as { error: { code: string } };
    expect(body.error.code).toBe("forbidden");

    const own = await post({
      Authorization: `Bearer ${apiKey}`,
      Origin: new URL(apiUrl).origin,
    });
    expect(own.status).toBe(200);
  });

  it("answers a GET or DELETE to an MCP endpoint 405 with Allow POST, to a caller with a credential and to one without", async () => {
    for (const path of ["/mcp", "/mcp/schema", "/mcp/admin"]) {
      for (const method of ["GET", "DELETE"]) {
        for (const headers of [
          {},
          { Authorization: `Bearer ${apiKey}` },
        ] as Record<string, string>[]) {
          const response = await fetch(new URL(path, apiUrl), {
            method,
            headers,
          });
          await response.body?.cancel();
          const what = `${method} ${path} ${Object.keys(headers).length === 0 ? "without" : "with"} a credential`;
          expect(response.status, what).toBe(405);
          expect(response.headers.get("allow"), what).toBe("POST");
        }
      }
      // The witness: a method no operation serves anywhere else is `404`, so the `405` is this endpoint's own.
      const other = await fetch(new URL(path, apiUrl), {
        method: "PUT",
        headers: { Authorization: `Bearer ${apiKey}` },
      });
      await other.body?.cancel();
      expect(other.status, path).toBe(404);
    }
  });
});

describe("protocol revisions", () => {
  it("serves a client of revision 2026-07-28 without an initialize handshake", async () => {
    const modern = await connectMcp(apiUrl, apiKey, "2026-07-28");
    try {
      expect(await toolNames(modern)).toEqual(ALL_TOOLS);
      expect(modern.methods).not.toContain("initialize");
    } finally {
      await modern.close();
    }
  });

  it("serves a client of revision 2025-11-25 that opens with initialize the same tools", async () => {
    const legacy = await connectMcp(apiUrl, apiKey, "2025-11-25");
    try {
      expect(legacy.methods[0]).toBe("initialize");
      expect(await toolNames(legacy)).toEqual(ALL_TOOLS);
    } finally {
      await legacy.close();
    }
  });

  it("answers subscriptions/listen with method not found and opens no stream", async () => {
    const send = (method: string) =>
      fetch(new URL("/mcp", apiUrl), {
        method: "POST",
        headers: {
          Authorization: `Bearer ${apiKey}`,
          "Content-Type": "application/json",
          Accept: "application/json, text/event-stream",
          "MCP-Protocol-Version": "2026-07-28",
          "Mcp-Method": method,
        },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 7,
          method,
          params: {
            ...(method === "subscriptions/listen"
              ? { notifications: { toolsListChanged: true } }
              : {}),
            _meta: {
              "io.modelcontextprotocol/protocolVersion": "2026-07-28",
              "io.modelcontextprotocol/clientCapabilities": {},
              "io.modelcontextprotocol/clientInfo": {
                name: "conformance",
                version: "0.0.0",
              },
            },
          },
        }),
      });
    // The witness: the same request is served for a method the endpoint serves.
    const listed = await send("tools/list");
    expect(listed.status).toBe(200);
    await listed.body?.cancel();

    const listen = await send("subscriptions/listen");
    expect(listen.headers.get("content-type")).toMatch(/^application\/json/);
    const body = (await listen.json()) as {
      id: number;
      error: { code: number };
    };
    expect(body.id).toBe(7);
    expect(body.error.code).toBe(-32601);
  });
});

describe("which tools a credential is offered", () => {
  it("lists the eight tools to a credential that writes a type", async () => {
    const writer = await connectMcp(
      apiUrl,
      await keyWith("writer", { "core.note": "write" }),
    );
    try {
      expect(await toolNames(writer)).toEqual(ALL_TOOLS);
    } finally {
      await writer.close();
    }
  });

  it("marks marfa_create as reaching outside the instance and no other tool", async () => {
    const { tools } = await mcp.client.listTools();
    const hints = Object.fromEntries(
      tools.map((tool) => [tool.name, tool.annotations?.openWorldHint]),
    );
    expect(Object.keys(hints).sort()).toEqual(ALL_TOOLS);
    for (const name of ALL_TOOLS) {
      expect(hints[name], name).toBe(name === "marfa_create");
    }
  });

  it("lists only marfa_overview, marfa_find, marfa_get and marfa_read_rows to a credential that only reads", async () => {
    const reader = await connectMcp(
      apiUrl,
      await keyWith("reader", { "core.note": "read" }),
    );
    try {
      expect(await toolNames(reader)).toEqual(READ_TOOLS);
    } finally {
      await reader.close();
    }
  });

  it("offers no tools at /mcp to a credential whose type map reaches no type", async () => {
    const key = await keyWith("none", {}, { permissions: ["webhooks.manage"] });
    const none = await connectMcp(apiUrl, key);
    try {
      expect(none.client.getServerCapabilities()?.tools).toBeUndefined();
    } finally {
      await none.close();
    }
    const schema = await connectMcp(apiUrl, key, "2026-07-28", "/mcp/schema");
    try {
      expect(await toolNames(schema)).toEqual(EVERY_CREDENTIAL_SCHEMA_TOOLS);
    } finally {
      await schema.close();
    }
    const admin = await connectMcp(apiUrl, key, "2026-07-28", "/mcp/admin");
    try {
      expect(await toolNames(admin)).toEqual([
        "marfa_manage_webhook",
        "marfa_webhooks",
      ]);
      toolResult(await callTool(admin, "marfa_webhooks", {}));
    } finally {
      await admin.close();
    }
  });
});

describe("calling a tool", () => {
  it("refuses a tool call naming an argument the tool does not take", async () => {
    const misspelled = await callTool(mcp, "marfa_find", { typ: "core.note" });
    expect(misspelled.isError).toBe(true);
    expect(misspelled.text).toMatch(/typ/);
    // The witness: the argument spelled right is taken.
    toolResult(await callTool(mcp, "marfa_find", { type: "core.note" }));
  });
});

describe("marfa_find", () => {
  it("names a part after a host the caller may read, and never after one it may not", async () => {
    const tag = `mcp-parts-${ctx.runId}`;
    const minted = await client.createKey({
      label: `${ctx.source}-parts`,
      source: `${ctx.source}-parts`,
      permissions: [],
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const reader = await connectMcp(apiUrl, minted.data.key);
    try {
      const made = async (
        type: string,
        properties: Record<string, unknown>,
      ) => {
        const r = await client.createItem({ type, properties, tags: [tag] });
        expect(r.status, JSON.stringify(r.error)).toBe(201);
        trackItem(ctx, r.data.item.id);
        return r.data.item.id;
      };
      const on = async (from_id: string, to_id: string) => {
        const r = await client.createEdge({
          from_id,
          to_id,
          edge_type: "comments-on",
        });
        expect(r.status, JSON.stringify(r.error)).toBe(201);
        trackEdge(ctx, r.data.edge.id);
      };
      const host = await made("core.note", { title: "Plan" });
      const secret = await made("core.bookmark", {
        title: "Secret host",
        url: "https://example.test/secret",
      });
      const seen = await made("core.note", { body: "Looks good" });
      const hidden = await made("core.note", { body: "On the secret" });
      await on(seen, host);
      await on(hidden, secret);

      const found = toolResult(
        await callTool(reader, "marfa_find", {
          type: "core.note",
          tags: [tag],
        }),
      ) as { items: { id: string; title: string; snippet?: string }[] };
      const byId = new Map(found.items.map((row) => [row.id, row]));
      expect(byId.get(seen)?.title).toBe("Comment On Plan");
      expect(byId.get(seen)?.snippet).toBe("Looks good");
      expect(byId.get(hidden)?.title).toBe("On the secret");
      expect(JSON.stringify(found)).not.toContain("Secret host");
    } finally {
      await reader.close();
    }
  });

  it("names a part by the types the caller may read, whatever its edge access", async () => {
    const tag = `mcp-parts-edges-${ctx.runId}`;
    const reader = async (label: string, edges: boolean) => {
      const minted = await client.createKey({
        label: `${ctx.source}-${label}`,
        source: `${ctx.source}-${label}`,
        permissions: [],
        type_permissions: { "core.note": "read", "core.bookmark": "read" },
        ...(edges && { edge_permissions: { "*": "read" } }),
      });
      expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
      trackKey(ctx, minted.data.id);
      return connectMcp(apiUrl, minted.data.key);
    };
    const host = await client.createItem({
      type: "core.note",
      properties: { title: "Plan" },
    });
    expect(host.status, JSON.stringify(host.error)).toBe(201);
    trackItem(ctx, host.data.item.id);
    const part = await client.createItem({
      type: "core.note",
      properties: { body: "Looks good" },
      tags: [tag],
    });
    expect(part.status, JSON.stringify(part.error)).toBe(201);
    trackItem(ctx, part.data.item.id);
    const edge = await client.createEdge({
      from_id: part.data.item.id,
      to_id: host.data.item.id,
      edge_type: "comments-on",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    trackEdge(ctx, edge.data.edge.id);

    for (const [label, edges] of [
      ["parts-edges", true],
      ["parts-no-edges", false],
    ] as const) {
      const connection = await reader(label, edges);
      try {
        const found = toolResult(
          await callTool(connection, "marfa_find", {
            type: "core.note",
            tags: [tag],
          }),
        ) as { items: { id: string; title: string }[] };
        expect(
          found.items.find((row) => row.id === part.data.item.id)?.title,
          label,
        ).toBe("Comment On Plan");
      } finally {
        await connection.close();
      }
    }
  });

  it("names a part in the bin after its host out of the bin, as the owner's bin does", async () => {
    const tag = `mcp-parts-binned-${ctx.runId}`;
    const host = await client.createItem({
      type: "core.note",
      properties: { title: "Plan" },
    });
    expect(host.status, JSON.stringify(host.error)).toBe(201);
    trackItem(ctx, host.data.item.id);
    const part = await client.createItem({
      type: "core.note",
      properties: { body: "Draft notes" },
      tags: [tag],
    });
    expect(part.status, JSON.stringify(part.error)).toBe(201);
    trackItem(ctx, part.data.item.id);
    const edge = await client.createEdge({
      from_id: part.data.item.id,
      to_id: host.data.item.id,
      edge_type: "attached-to",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    trackEdge(ctx, edge.data.edge.id);
    expect((await client.deleteItem(part.data.item.id)).status).toBe(200);

    const found = toolResult(
      await callTool(mcp, "marfa_find", {
        type: "core.note",
        tags: [tag],
        state: "trashed",
      }),
    ) as { items: { id: string; title: string }[] };
    expect(found.items.find((row) => row.id === part.data.item.id)?.title).toBe(
      "Attached To Plan",
    );
  });

  it("names a highlight in the bin after its source in the bin only for a caller that may read the source", async () => {
    const tag = `mcp-excerpts-binned-${ctx.runId}`;
    const minted = await client.createKey({
      label: `${ctx.source}-excerpts`,
      source: `${ctx.source}-excerpts`,
      permissions: [],
      type_permissions: { "core.highlight": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const book = await client.createItem({
      type: "core.media.book",
      properties: { title: "Secret book" },
    });
    expect(book.status, JSON.stringify(book.error)).toBe(201);
    trackItem(ctx, book.data.item.id);
    const highlight = await client.createItem({
      type: "core.highlight",
      properties: { text: "A passage" },
      tags: [tag],
    });
    expect(highlight.status, JSON.stringify(highlight.error)).toBe(201);
    trackItem(ctx, highlight.data.item.id);
    const edge = await client.createEdge({
      from_id: highlight.data.item.id,
      to_id: book.data.item.id,
      edge_type: "excerpt-of",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    trackEdge(ctx, edge.data.edge.id);
    expect((await client.deleteItem(book.data.item.id)).status).toBe(200);

    const titles = async (caller: typeof mcp) => {
      const found = toolResult(
        await callTool(caller, "marfa_find", {
          type: "core.highlight",
          tags: [tag],
          state: "trashed",
        }),
      ) as { items: { title: string }[] };
      return found.items.map(({ title }) => title);
    };
    expect(await titles(mcp)).toEqual(["Excerpt From Secret book"]);
    const reader = await connectMcp(apiUrl, minted.data.key);
    try {
      expect(await titles(reader)).toEqual(["Untitled"]);
    } finally {
      await reader.close();
    }
  });

  it("names a part after its oldest host when it has more hosts than an item read carries", async () => {
    const tag = `mcp-many-hosts-${ctx.runId}`;
    const reader = await connectMcp(apiUrl, apiKey);
    try {
      const made = async (
        properties: Record<string, unknown>,
        tags: string[],
      ) => {
        const r = await client.createItem({
          type: "core.note",
          properties,
          tags,
        });
        expect(r.status, JSON.stringify(r.error)).toBe(201);
        trackItem(ctx, r.data.item.id);
        return r.data.item.id;
      };
      const part = await made({ body: "Shared file" }, [tag]);
      // One more host than the 50 edges a block of `item.edges` carries.
      for (let at = 0; at <= 50; at += 1) {
        const host = await made({ title: `Host ${String(at)}` }, [
          `${tag}-host`,
        ]);
        const r = await client.createEdge({
          from_id: part,
          to_id: host,
          edge_type: "attached-to",
        });
        expect(r.status, JSON.stringify(r.error)).toBe(201);
        trackEdge(ctx, r.data.edge.id);
      }

      const found = toolResult(
        await callTool(reader, "marfa_find", {
          type: "core.note",
          tags: [tag],
        }),
      ) as { items: { id: string; title: string }[] };
      expect(found.items.find((row) => row.id === part)?.title).toBe(
        "Attached To Host 0",
      );
    } finally {
      await reader.close();
    }
  });
});

describe("marfa_find by url", () => {
  it("finds the items that hold a web page's address however it is written, naming the fields that hold it", async () => {
    const base = `https://mcp-${ctx.runId}-${randomUUID().slice(0, 8)}.example.com`;
    const made = async (type: string, properties: Record<string, unknown>) => {
      const r = await client.createItem({ type, properties });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };
    const saved = await made("core.bookmark", {
      title: "Saved",
      url: `${base}/page`,
    });
    const mentions = await made("core.bookmark", {
      url: `${base}/other`,
      source_url: `${base}/page?utm_source=x`,
    });
    const binned = await made("core.task", {
      title: "Binned",
      url: `${base}/page`,
    });
    expect((await client.deleteItem(binned)).status).toBe(200);
    type Found = {
      items: {
        id: string;
        fields: string[];
        state?: string;
        web_url: string;
      }[];
    };
    const found = toolResult(
      await callTool(mcp, "marfa_find", {
        url: `http://www.${base.slice(8)}/page/#top`,
      }),
    ) as Found;
    expect(
      Object.fromEntries(found.items.map((item) => [item.id, item.fields])),
    ).toEqual({ [saved]: ["url"], [mentions]: ["source_url"] });
    expect(found.items.every((item) => item.web_url.length > 0)).toBe(true);
    const inBin = toolResult(
      await callTool(mcp, "marfa_find", {
        url: `${base}/page`,
        state: "trashed",
      }),
    ) as Found;
    expect(inBin.items.map((item) => [item.id, item.state])).toEqual([
      [binned, "trashed"],
    ]);
    const typed = toolResult(
      await callTool(mcp, "marfa_find", {
        url: `${base}/page`,
        type: "core.bookmark",
        state: "any",
      }),
    ) as Found;
    expect(typed.items.map((item) => item.id).sort()).toEqual(
      [saved, mentions].sort(),
    );
  });

  it("refuses url with any argument but state and type, a state it does not take, and an address that is not a URL", async () => {
    for (const other of [
      { query: "page" },
      { tags: ["x"] },
      { limit: 5 },
      { filter: 'type eq "core.note"' },
      { state: "deleted" },
      { state: "revoked" },
      { state: 5 },
    ]) {
      const error = toolError(
        await callTool(mcp, "marfa_find", {
          url: "https://example.com/",
          ...other,
        }),
      );
      expect(error.code, JSON.stringify(other)).toBe("validation_error");
    }
    const error = toolError(
      await callTool(mcp, "marfa_find", { url: "example.com/page" }),
    );
    expect(error.code).toBe("validation_error");
    for (const state of ["active", "archived", "trashed", "any"]) {
      toolResult(
        await callTool(mcp, "marfa_find", {
          url: "https://example.com/",
          state,
        }),
      );
    }
  });

  it("refuses a type with url as POST /items/addresses refuses it", async () => {
    const asked = await client.findItemsByAddress({
      addresses: ["https://example.com/"],
      type: ["core.bookmrk"],
    });
    expect(asked.status).toBe(400);
    const error = toolError(
      await callTool(mcp, "marfa_find", {
        url: "https://example.com/",
        type: "core.bookmrk",
      }),
    );
    expect(error.code).toBe(asked.error?.error.code);
    toolResult(
      await callTool(mcp, "marfa_find", {
        url: "https://example.com/",
        type: "core.bookmark",
      }),
    );
  });
});

describe("marfa_find when more items match than it returns", () => {
  it("names a next_cursor that reads the rest and a hint, and none of either once nothing is left", async () => {
    const tag = `mcp-more-${ctx.runId}`;
    for (const body of ["one", "two", "three"]) {
      const made = await client.createItem({
        type: "core.note",
        properties: { body },
        tags: [tag],
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackItem(ctx, made.data.item.id);
    }
    const first = toolResult(
      await callTool(mcp, "marfa_find", { tags: [tag], limit: 2 }),
    ) as { items: { id: string }[]; next_cursor: string | null; hint?: string };
    expect(first.items).toHaveLength(2);
    expect(first.next_cursor).toEqual(expect.any(String));
    expect(first.hint).toMatch(/more items match/i);
    expect(first.hint).toMatch(/narrow/i);
    expect(first.hint).toContain("next_cursor");

    const rest = toolResult(
      await callTool(mcp, "marfa_find", {
        tags: [tag],
        limit: 2,
        cursor: first.next_cursor,
      }),
    ) as { items: { id: string }[]; next_cursor: string | null; hint?: string };
    expect(rest.items).toHaveLength(1);
    expect(first.items.map((item) => item.id)).not.toContain(rest.items[0]?.id);
    expect(rest.next_cursor).toBeNull();
    expect(rest).not.toHaveProperty("hint");
  });
});

describe("marfa_find with a filter", () => {
  it("selects the items that GET /items selects by the same filter, with a query or none", async () => {
    const tag = `mcp-filter-${ctx.runId}`;
    const word = `mcpfilter${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const made = async (properties: Record<string, unknown>) => {
      const r = await client.createItem({
        type: "core.note",
        properties: { body: word, ...properties },
        tags: [tag],
      });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };
    const red = await made({ colour: "red", size: 1 });
    const green = await made({ colour: "green", size: 2 });
    const blue = await made({ colour: "blue", size: 2 });
    const idsOf = (answer: Record<string, unknown>): string[] =>
      (answer.items as { id?: string; item?: { id: string } }[])
        .map((entry) => entry.id ?? entry.item?.id ?? "")
        .sort();
    const found = async (filter: string, query?: string) =>
      idsOf(
        toolResult(
          await callTool(mcp, "marfa_find", {
            tags: [tag],
            filter,
            ...(query === undefined ? {} : { query }),
          }),
        ),
      );
    const listed = async (filter: string) => {
      const r = await client.listItems({ tags: [tag], filter, limit: 100 });
      expect(r.ok, JSON.stringify(r.error)).toBe(true);
      return r.data.data.map((item) => item.id).sort();
    };

    const grouped =
      '(properties.colour eq "red" OR properties.colour eq "blue") AND properties.size gte 1';
    const listedIn = 'properties.colour in ["green", "blue"]';
    expect(await found(grouped)).toEqual([blue, red].sort());
    expect(await found(grouped)).toEqual(await listed(grouped));
    expect(await found(listedIn)).toEqual([blue, green].sort());
    expect(await found(listedIn)).toEqual(await listed(listedIn));
    expect(await found(listedIn, word)).toEqual([blue, green].sort());
    expect(await found(grouped, word)).toEqual([blue, red].sort());
    expect(await found('properties.colour eq "red"', word)).toEqual([red]);
  });

  it("refuses a filter that GET /items refuses, with validation_error", async () => {
    for (const filter of [
      'properties.a eq "x" AND properties.b eq "y" OR properties.c eq "z"',
      '(properties.a eq "x" OR (properties.b eq "y" AND properties.c eq "z"))',
      '(properties.a eq "x"',
      "properties.a in []",
      'properties.a in ["a", null]',
      "properties.a like 1",
    ]) {
      const listed = await client.rawRequest(
        `/items?filter=${encodeURIComponent(filter)}`,
      );
      expect(listed.status, filter).toBe(400);
      for (const query of [undefined, "word"]) {
        const error = toolError(
          await callTool(mcp, "marfa_find", {
            filter,
            ...(query === undefined ? {} : { query }),
          }),
        );
        expect(error.code, `${filter} ${String(query)}`).toBe(
          "validation_error",
        );
      }
    }
  });
});

describe("marfa_get", () => {
  const ANSWER_BUDGET = 40_000;

  async function readByParts(id: string, field: string, from: number) {
    let text = "";
    let offset: number | null = from;
    while (offset !== null) {
      const answer = await callTool(mcp, "marfa_get", {
        ids: [id],
        field,
        offset,
      });
      expect(answer.text.length).toBeLessThanOrEqual(ANSWER_BUDGET);
      const part = toolResult(answer);
      text += part.text as string;
      offset = part.next_offset as number | null;
    }
    return text;
  }

  it("cuts a long text field to fit the answer and reads the rest by offset", async () => {
    const long = 'a "quoted" line\n'.repeat(6_000);
    const { id } = await note(long);
    const answer = await callTool(mcp, "marfa_get", { ids: [id] });
    expect(answer.text.length).toBeLessThanOrEqual(ANSWER_BUDGET);
    const got = toolResult(answer);
    const [cut] = got.cut as { field: string; next_offset: number }[];
    expect(cut).toMatchObject({ id, field: "body" });
    const [item] = got.items as { properties: { body: string } }[];
    const rest = await readByParts(id, "body", cut?.next_offset ?? 0);
    expect((item?.properties.body ?? "") + rest).toBe(long);
  });

  it("leaves out a large list field, names it as cut and reads it back as JSON text", async () => {
    const steps = Array.from({ length: 4_000 }, (_, i) => ({
      step: i,
      done: false,
    }));
    const made = await client.createItem({
      type: "core.note",
      properties: { body: "plan", steps },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const id = made.data.item.id;

    const answer = await callTool(mcp, "marfa_get", { ids: [id] });
    expect(answer.text.length).toBeLessThanOrEqual(ANSWER_BUDGET);
    const got = toolResult(answer);
    const [item] = got.items as { properties: Record<string, unknown> }[];
    expect(item?.properties.body).toBe("plan");
    expect(item?.properties).not.toHaveProperty("steps");
    const [cut] = got.cut as { field: string; next_offset: number }[];
    expect(cut).toMatchObject({ id, field: "steps", json: true });
    expect(
      JSON.parse(await readByParts(id, "steps", cut?.next_offset ?? 0)),
    ).toEqual(steps);
  });

  it("leaves out the items that do not fit and names them", async () => {
    const tags = Array.from(
      { length: 100 },
      (_, i) => `${String(i).padStart(3, "0")}-${"t".repeat(120)}`,
    );
    const ids: string[] = [];
    for (let i = 0; i < 5; i++) {
      const made = await client.createItem({
        type: "core.note",
        properties: { body: `tagged ${String(i)}` },
        tags,
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackItem(ctx, made.data.item.id);
      ids.push(made.data.item.id);
    }
    const answer = await callTool(mcp, "marfa_get", { ids });
    expect(answer.text.length).toBeLessThanOrEqual(ANSWER_BUDGET);
    const got = toolResult(answer);
    const returned = (got.items as { id: string }[]).map((item) => item.id);
    const left = got.not_returned as string[];
    expect(returned.length).toBeGreaterThan(0);
    expect(left.length).toBeGreaterThan(0);
    expect([...returned, ...left]).toEqual(ids);
  });
});

describe("marfa_create by source_id", () => {
  async function saved(
    sourceId: string,
    fields: Record<string, unknown> = {},
  ): Promise<Record<string, unknown>> {
    const made = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "first" },
        source_id: sourceId,
        ...fields,
      }),
    );
    trackItem(ctx, made.id as string);
    return made;
  }

  async function tagsOf(id: string): Promise<string[]> {
    const read = await client.getItem(id, "any");
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    return [...read.data.metadata.tags].sort();
  }

  it("creates the item under the source_id when no item holds it", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const made = await saved(sourceId);
    expect(made).toMatchObject({ created: true, updated: false });
    const read = await client.getItem(made.id as string);
    expect(read.data.item.source_id).toBe(sourceId);
  });

  it("updates the item a source_id of the credential's source holds and creates none", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId);
    const again = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "second" },
        source_id: sourceId,
      }),
    );
    expect(again).toMatchObject({
      id: first.id,
      created: false,
      updated: true,
    });
    expect(again.version).toBeGreaterThan(first.version as number);
    const read = await client.getItem(first.id as string);
    expect(read.data.item.properties.body).toBe("second");
    const held = await client.listItems({
      source: ctx.source,
      filter: `source_id eq "${sourceId}"`,
      limit: 10,
    });
    expect(held.ok, JSON.stringify(held.error)).toBe(true);
    expect(held.data.data.map((item) => item.id)).toEqual([first.id]);
  });

  it("answers created and updated false for a repeat that would leave the item as it stands", async () => {
    for (const lands of [
      { source_id: `notice-${randomUUID()}` },
      { id: uuidv7() },
    ]) {
      const body = {
        type: "core.note",
        properties: { body: "first" },
        ...lands,
      };
      const first = toolResult(
        await callTool(mcp, "marfa_create", { ...body, tags: ["notice"] }),
      );
      trackItem(ctx, first.id as string);
      const again = toolResult(await callTool(mcp, "marfa_create", body));
      expect(again, JSON.stringify(lands)).toMatchObject({
        id: first.id,
        version: first.version,
        created: false,
        updated: false,
      });
      const read = await client.getItem(first.id as string);
      expect(read.data.item.version).toBe(first.version);
    }
  });

  it("updates an archived item a source_id holds and leaves one in the trash as it stands", async () => {
    const archivedKey = `notice-${randomUUID()}`;
    const archived = await saved(archivedKey);
    const shelved = await client.transitionItem(
      archived.id as string,
      "archived",
    );
    expect(shelved.ok, JSON.stringify(shelved.error)).toBe(true);
    const updated = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "second" },
        source_id: archivedKey,
      }),
    );
    expect(updated).toMatchObject({
      id: archived.id,
      created: false,
      updated: true,
    });
    const readArchived = await client.getItem(archived.id as string, "any");
    expect(readArchived.data.item).toMatchObject({
      state: "archived",
      properties: { body: "second" },
    });

    for (const lands of [
      { source_id: `notice-${randomUUID()}` },
      { id: uuidv7() },
    ]) {
      const binned = toolResult(
        await callTool(mcp, "marfa_create", {
          type: "core.note",
          properties: { body: "first" },
          ...lands,
        }),
      );
      trackItem(ctx, binned.id as string);
      const trashed = await client.deleteItem(binned.id as string);
      expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);
      const held = await client.getItem(binned.id as string, "any");
      const again = toolResult(
        await callTool(mcp, "marfa_create", {
          type: "core.note",
          properties: { body: "second" },
          ...lands,
        }),
      );
      expect(again, JSON.stringify(lands)).toMatchObject({
        id: binned.id,
        created: false,
        updated: false,
      });
      const readBinned = await client.getItem(binned.id as string, "any");
      expect(readBinned.data.item).toMatchObject({
        state: "trashed",
        version: held.data.item.version,
        properties: { body: "first" },
      });
    }
  });

  it("refuses a source_id an item of another type holds with type_mismatch, as POST /items does", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId);
    const direct = await client.createItem({
      type: "core.task",
      properties: { title: "late" },
      source_id: sourceId,
    });
    expect(direct.status).toBe(409);
    const refused = toolError(
      await callTool(mcp, "marfa_create", {
        type: "core.task",
        properties: { title: "late" },
        source_id: sourceId,
      }),
    );
    expect(refused.code).toBe(direct.error?.error.code);
    expect(refused.code).toBe("type_mismatch");
    const read = await client.getItem(first.id as string);
    expect(read.data.item).toMatchObject({
      type: "core.note",
      version: first.version,
    });
  });

  it("refuses a stale version that changes a field changed since with version_conflict, and writes nothing", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId);
    const moved = await client.updateItem(first.id as string, {
      version: first.version as number,
      properties: { body: "moved" },
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);

    const direct = await client.createItem({
      type: "core.note",
      properties: { body: "late" },
      source_id: sourceId,
      version: first.version as number,
    });
    expect(direct.status).toBe(409);
    const refused = toolError(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "late" },
        source_id: sourceId,
        version: first.version,
      }),
    );
    expect(refused.code).toBe(direct.error?.error.code);
    expect(refused.code).toBe("version_conflict");
    const read = await client.getItem(first.id as string);
    expect(read.data.item).toMatchObject({
      version: moved.data.item.version,
      properties: { body: "moved" },
    });
  });

  it("refuses a version the item never held, 0 included, with ancestor_unavailable, and writes nothing", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId);
    for (const version of [0, (first.version as number) + 5]) {
      const direct = await client.createItem({
        type: "core.note",
        properties: { body: "late" },
        source_id: sourceId,
        version,
      });
      expect(direct.status, String(version)).toBe(409);
      const refused = toolError(
        await callTool(mcp, "marfa_create", {
          type: "core.note",
          properties: { body: "late" },
          source_id: sourceId,
          version,
        }),
      );
      expect(refused.code, String(version)).toBe(direct.error?.error.code);
      expect(refused.code).toBe("ancestor_unavailable");
    }
    const read = await client.getItem(first.id as string);
    expect(read.data.item).toMatchObject({
      version: first.version,
      properties: { body: "first" },
    });
  });

  it("merges a stale version that changes no field changed since", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId, {
      properties: { title: "first title", body: "first" },
    });
    const moved = await client.updateItem(first.id as string, {
      version: first.version as number,
      properties: { body: "moved" },
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);

    const merged = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { title: "new title" },
        source_id: sourceId,
        version: first.version,
      }),
    );
    expect(merged).toMatchObject({
      id: first.id,
      created: false,
      updated: true,
    });
    expect(merged.version).toBeGreaterThan(moved.data.item.version);
    const read = await client.getItem(first.id as string);
    expect(read.data.item.properties).toMatchObject({
      title: "new title",
      body: "moved",
    });
  });

  it("replaces the item's tags when a repeat names tags, and keeps a person's tag when it names none", async () => {
    const sourceId = `notice-${randomUUID()}`;
    const first = await saved(sourceId, { tags: ["notice"] });
    const id = first.id as string;
    const added = await client.addTags(id, ["mine"]);
    expect(added.ok, JSON.stringify(added.error)).toBe(true);
    expect(await tagsOf(id)).toEqual(["mine", "notice"]);

    const untagged = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "second" },
        source_id: sourceId,
      }),
    );
    expect(untagged).toMatchObject({ id, updated: true });
    expect(await tagsOf(id)).toEqual(["mine", "notice"]);

    const tagged = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "second" },
        source_id: sourceId,
        tags: ["raised"],
      }),
    );
    expect(tagged).toMatchObject({ id, updated: true, tags: ["raised"] });
    expect(await tagsOf(id)).toEqual(["raised"]);
  });
});

describe("marfa_update", () => {
  it("answers a stale version with version_conflict, the item as it is now and the fields changed since", async () => {
    const made = await note("one");
    const moved = await client.updateItem(made.id, {
      version: made.version,
      properties: { body: "two" },
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);

    const error = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        properties: { title: "Renamed", body: "three" },
        add_tags: ["late"],
      }),
    );
    expect(error.code).toBe("version_conflict");
    expect(error.current).toMatchObject({
      id: made.id,
      version: moved.data.item.version,
    });
    expect(error.conflicting_fields).toEqual(["body"]);

    const held = await client.createItem({
      type: "core.note",
      properties: { body: "kept", title: "Old" },
    });
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    trackItem(ctx, held.data.item.id);
    const retitled = await client.updateItem(held.data.item.id, {
      version: held.data.item.version,
      properties: { title: "New" },
    });
    expect(retitled.ok, JSON.stringify(retitled.error)).toBe(true);
    const cleared = toolError(
      await callTool(mcp, "marfa_update", {
        id: held.data.item.id,
        version: held.data.item.version,
        clear_properties: ["title", "body"],
      }),
    );
    expect(cleared.code).toBe("version_conflict");
    expect(cleared.conflicting_fields).toEqual(["title"]);
  });

  it("leaves the item unchanged when called with a stale version", async () => {
    const made = await note("one");
    const target = await note("target");
    const moved = await client.updateItem(made.id, {
      version: made.version,
      properties: { body: "two" },
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);

    const change = {
      id: made.id,
      properties: { title: "Renamed" },
      add_tags: ["late"],
      add_edges: [{ edge_type: "references", to_id: target.id }],
      state: "archived",
      from: "active",
    };
    const error = toolError(
      await callTool(mcp, "marfa_update", { ...change, version: made.version }),
    );
    expect(error.conflicting_fields).toEqual([]);
    const after = await client.getItem(made.id);
    expect(after.data.item.version).toBe(moved.data.item.version);
    expect(after.data.item.state).toBe("active");
    expect(after.data.item.properties).not.toHaveProperty("title");
    expect(after.data.metadata.tags).not.toContain("late");
    expect(after.data.item.edges?.references?.data ?? []).toEqual([]);
    // The witness: the same call at the current version makes every change.
    toolResult(
      await callTool(mcp, "marfa_update", {
        ...change,
        version: moved.data.item.version,
      }),
    );
    const changed = await client.getItem(made.id);
    expect(changed.data.item.state).toBe("archived");
    expect(changed.data.item.properties).toMatchObject({ title: "Renamed" });
    expect(changed.data.metadata.tags).toContain("late");
    expect(changed.data.item.edges?.references?.data).toHaveLength(1);
  });
});

describe("marfa_update state", () => {
  it("refuses a state change from a state the item has left, and restores only from the trash", async () => {
    const made = await note("one");
    expect((await client.transitionItem(made.id, "archived")).status).toBe(200);
    expect((await client.deleteItem(made.id)).status).toBe(200);

    const stale = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "active",
        from: "archived",
      }),
    );
    expect(stale.code).toBe("state_conflict");
    expect(stale.details).toEqual({ expected: "archived", actual: "trashed" });
    expect(await stateOf(made.id)).toBeNull();
    expect(await anyStateOf(made.id)).toBe("trashed");

    const active = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "active",
        from: "active",
      }),
    );
    expect(active.code).toBe("state_conflict");
    expect(await anyStateOf(made.id)).toBe("trashed");

    // The witness: from the state the agent read, the same call restores.
    const restored = toolResult(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "active",
        from: "trashed",
      }),
    );
    expect(restored.state).toBe("active");
    expect(await stateOf(made.id)).toBe("active");
  });

  it("archives and unarchives from the state the agent read", async () => {
    const made = await note("one");
    const archived = toolResult(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "archived",
        from: "active",
      }),
    );
    expect(archived.state).toBe("archived");
    const back = toolResult(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "active",
        from: "archived",
      }),
    );
    expect(back.state).toBe("active");
    expect(await stateOf(made.id)).toBe("active");
  });

  it("refuses a state without from and a from without state, and writes nothing", async () => {
    const made = await note("one");
    const noFrom = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "archived",
        add_tags: ["late"],
      }),
    );
    expect(noFrom.code).toBe("validation_error");
    const noState = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        from: "active",
        add_tags: ["late"],
      }),
    );
    expect(noState.code).toBe("validation_error");
    const after = await client.getItem(made.id);
    expect(after.data.item.version).toBe(made.version);
    expect(after.data.item.state).toBe("active");
    expect(after.data.metadata.tags).not.toContain("late");
    // The witness: both together make the changes.
    toolResult(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        state: "archived",
        from: "active",
        add_tags: ["late"],
      }),
    );
    const changed = await client.getItem(made.id);
    expect(changed.data.item.state).toBe("archived");
    expect(changed.data.metadata.tags).toContain("late");
  });

  it("refuses a from the item is not in before any other step writes", async () => {
    const made = await note("one");
    const refused = toolError(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        properties: { title: "Renamed" },
        state: "active",
        from: "archived",
      }),
    );
    expect(refused.code).toBe("state_conflict");
    expect(refused.details).toEqual({ expected: "archived", actual: "active" });
    expect(refused.applied).toBeUndefined();
    const after = await client.getItem(made.id);
    expect(after.data.item.version).toBe(made.version);
    expect(after.data.item.properties).not.toHaveProperty("title");
    // The witness: from the state it is in, the property change lands.
    toolResult(
      await callTool(mcp, "marfa_update", {
        id: made.id,
        version: made.version,
        properties: { title: "Renamed" },
        state: "active",
        from: "active",
      }),
    );
    const changed = await client.getItem(made.id);
    expect(changed.data.item.properties).toMatchObject({ title: "Renamed" });
  });
});

describe("marfa_delete", () => {
  it("trashes nothing when called without a confirmation", async () => {
    const parent = await family(1);
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [parent] }),
    );
    expect(preview.total).toBe(2);
    expect(typeof preview.confirm).toBe("string");
    expect(await stateOf(parent)).toBe("active");
  });

  it("trashes the items with the confirmation the preview gave", async () => {
    const parent = await family(1);
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [parent] }),
    );
    const done = toolResult(
      await callTool(mcp, "marfa_delete", {
        ids: [parent],
        confirm: preview.confirm,
      }),
    );
    expect(done.trashed).toEqual([parent]);
    expect(await stateOf(parent)).toBeNull();
  });

  it("trashes every named item and an item they share, counting it once", async () => {
    // `parent-of` gives a child one parent, so the shared item hangs from a
    // cascading edge type that allows several.
    const edgeType = `mock.shares.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      id: edgeType,
      label: "Shares",
      cardinality: "many-to-many",
      cascade_on_delete: "cascade",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, edgeType);
    const a = await note("first parent");
    const b = await note("second parent");
    const shared = (await note("shared")).id;
    for (const parent of [a, b]) {
      const edge = await client.createEdge({
        from_id: parent.id,
        to_id: shared,
        edge_type: edgeType,
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      trackEdge(ctx, edge.data.edge.id);
    }
    const ids = [a.id, b.id];
    const preview = toolResult(await callTool(mcp, "marfa_delete", { ids }));
    expect(preview.total).toBe(3);
    const done = toolResult(
      await callTool(mcp, "marfa_delete", { ids, confirm: preview.confirm }),
    );
    expect(done).toMatchObject({ trashed: ids, total: 3 });
    for (const id of [...ids, shared]) expect(await stateOf(id)).toBeNull();
  });

  it("refuses a confirmation when what would be trashed changed since the preview", async () => {
    const parent = await family(1);
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [parent] }),
    );
    await addChild(parent);
    const error = toolError(
      await callTool(mcp, "marfa_delete", {
        ids: [parent],
        confirm: preview.confirm,
      }),
    );
    expect(error.code).toBe("confirmation_stale");
    expect(error.total).toBe(3);
    expect(await stateOf(parent)).toBe("active");
  });

  it("refuses a confirmation when an item past the preview's list changed", async () => {
    const parent = await note("parent");
    const children: string[] = [];
    for (let i = 0; i < 102; i++) children.push(await addChild(parent));
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [parent.id] }),
    );
    const listed = new Set(
      (
        preview.preview as { also_trashes: { id: string }[] }[]
      )[0]?.also_trashes.map((item) => item.id),
    );
    const unlisted = children.find((child) => !listed.has(child));
    if (unlisted === undefined) throw new Error("every child is listed");
    const read = await client.getItem(unlisted);
    const edited = await client.updateItem(unlisted, {
      version: read.data.item.version,
      properties: { body: "edited" },
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);

    const error = toolError(
      await callTool(mcp, "marfa_delete", {
        ids: [parent.id],
        confirm: preview.confirm,
      }),
    );
    expect(error.code).toBe("confirmation_stale");
    expect(error.total).toBe(103);
    expect(await stateOf(parent.id)).toBe("active");
  });

  it("refuses a confirmation another credential got", async () => {
    const parent = await family(0);
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [parent] }),
    );
    const other = await connectMcp(
      apiUrl,
      await keyWith("other-deleter", { "*": "write" }),
    );
    try {
      const error = toolError(
        await callTool(other, "marfa_delete", {
          ids: [parent],
          confirm: preview.confirm,
        }),
      );
      expect(error.code).toBe("confirmation_stale");
    } finally {
      await other.close();
    }
    expect(await stateOf(parent)).toBe("active");
  });
});

describe("the schema and admin endpoints", () => {
  async function schemaKey(label: string): Promise<string> {
    return keyWith(
      label,
      { "*": "write" },
      { permissions: ["schema.write"], metadata_permissions: { "*": "write" } },
    );
  }

  it("lists the eight tools and every schema tool at /mcp/schema to a credential that may use each", async () => {
    const schema = await connectMcp(
      apiUrl,
      await schemaKey("schema-lister"),
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      expect(await toolNames(schema)).toEqual(
        [...ALL_TOOLS, ...SCHEMA_TOOLS].sort(),
      );
    } finally {
      await schema.close();
    }
  });

  it("lists only the read tools and the schema tools every credential gets at /mcp/schema to a credential that only reads", async () => {
    const reader = await connectMcp(
      apiUrl,
      await keyWith("schema-reader", { "core.note": "read" }),
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      expect(await toolNames(reader)).toEqual(
        [
          ...READ_TOOLS,
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          ...TRANSFER_READ_TOOLS,
        ].sort(),
      );
    } finally {
      await reader.close();
    }
  });

  it("lists each admin tool at /mcp/admin only to a credential that holds its permission", async () => {
    const admin = await connectMcp(
      apiUrl,
      await keyWith(
        "admin-lister",
        { "core.note": "write" },
        { permissions: ["audit.read", "keys.mint", "webhooks.manage"] },
      ),
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      expect(await toolNames(admin)).toEqual(
        [
          ...ALL_TOOLS,
          ...adminToolsFor(["audit.read", "keys.mint", "webhooks.manage"]),
        ].sort(),
      );
    } finally {
      await admin.close();
    }
    const reader = await connectMcp(
      apiUrl,
      await keyWith("admin-reader", { "core.note": "read" }),
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      expect(await toolNames(reader)).toEqual(READ_TOOLS);
    } finally {
      await reader.close();
    }
  });

  it("lists every admin tool at /mcp/admin to a credential that holds every permission and reaches no type", async () => {
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const admin = await connectMcp(
      apiUrl,
      management,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      expect(await toolNames(admin)).toEqual(ADMIN_TOOLS);
      const health = toolResult(await callTool(admin, "marfa_health", {}));
      expect(health.health).toMatchObject({ status: expect.any(String) });
      const { tools } = await admin.client.listTools();
      const choices = (name: string, field: string): unknown[] => {
        const schema = tools.find((tool) => tool.name === name)?.inputSchema as
          { properties: Record<string, { enum?: unknown[] }> } | undefined;
        return schema?.properties[field]?.enum ?? [];
      };
      expect(choices("marfa_maintain", "action")).toEqual([
        "run_housekeeping",
        "cancel_job",
        "confirm_clock",
      ]);
      expect(choices("marfa_rename_sign_in", "kind")).toEqual([
        "sign_in",
        "passkey",
      ]);
      const withheld =
        /restore(?!_backup)|archive|upload|export(?!$)|claim|recover|password|passkey/;
      // The witness: the pattern matches the names of the withheld tasks, and not the backup restore.
      expect(withheld.test("marfa_add_passkey")).toBe(true);
      expect(withheld.test("marfa_change_password")).toBe(true);
      expect(withheld.test("marfa_restore_archive")).toBe(true);
      expect(withheld.test("marfa_restore")).toBe(true);
      expect(withheld.test("marfa_restore_backup")).toBe(false);
      expect(withheld.test("marfa_export_instance")).toBe(true);
      expect(withheld.test("marfa_export")).toBe(false);
      expect(
        tools.map((tool) => tool.name).filter((name) => withheld.test(name)),
      ).toEqual([]);
    } finally {
      await admin.close();
    }
  });

  it("lists each schema tool at /mcp/schema to a credential that holds only the one thing it needs", async () => {
    const reads = { "core.note": "read" } as const;
    const cases: {
      name: string;
      type_map: Record<string, "read" | "write">;
      reach: Parameters<typeof keyWith>[2];
      tools: string[];
    }[] = [
      {
        name: "read only",
        type_map: reads,
        reach: {},
        tools: [
          ...READ_TOOLS,
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          ...TRANSFER_READ_TOOLS,
        ],
      },
      {
        name: "schema.write alone",
        type_map: reads,
        reach: { permissions: ["schema.write"] },
        tools: [
          ...READ_TOOLS,
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          ...TRANSFER_READ_TOOLS,
          "marfa_save_type",
        ],
      },
      {
        name: "metadata.types alone",
        type_map: reads,
        reach: { metadata_permissions: { types: "write" } },
        tools: [
          ...READ_TOOLS,
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          ...TRANSFER_READ_TOOLS,
          "marfa_save_type",
        ],
      },
      {
        name: "write on system.view alone",
        type_map: { "system.view": "write" },
        reach: {},
        tools: [
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          "marfa_save_view",
          "marfa_move_items",
          "marfa_bulk_save",
          "marfa_import",
          ...TRANSFER_READ_TOOLS,
          "marfa_create",
          "marfa_delete",
          "marfa_find",
          "marfa_get",
          "marfa_overview",
          "marfa_read_rows",
          "marfa_update",
          "marfa_write_rows",
        ],
      },
      {
        name: "write on one other type alone",
        type_map: { "core.note": "write" },
        reach: {},
        tools: [
          ...ALL_TOOLS,
          ...EVERY_CREDENTIAL_SCHEMA_TOOLS,
          "marfa_move_items",
          "marfa_bulk_save",
          "marfa_import",
          ...TRANSFER_READ_TOOLS,
        ],
      },
    ];
    for (const { name, type_map, reach, tools } of cases) {
      const connection = await connectMcp(
        apiUrl,
        await keyWith(
          `schema-one-${name.replace(/\W+/g, "-")}`,
          type_map,
          reach,
        ),
        "2026-07-28",
        "/mcp/schema",
      );
      try {
        expect(await toolNames(connection), name).toEqual([...tools].sort());
      } finally {
        await connection.close();
      }
    }
  });

  it("lists each admin tool at /mcp/admin to a credential that holds only one of the permissions that opens it", async () => {
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const manager = new MarfaClient({ baseUrl: apiUrl, apiKey: management });
    const cases = Object.entries(ADMIN_TOOLS_BY_PERMISSION);
    for (const [permission, tools] of cases) {
      const label = `${ctx.source}-admin-${permission}`;
      const minted = await manager.createKey({
        label,
        source: label,
        permissions: [permission],
        type_permissions: {},
      });
      expect(minted.ok, `${permission}: ${JSON.stringify(minted.error)}`).toBe(
        true,
      );
      const connection = await connectMcp(
        apiUrl,
        minted.data.key,
        "2026-07-28",
        "/mcp/admin",
      );
      try {
        expect(await toolNames(connection), permission).toEqual(
          [...tools].sort(),
        );
      } finally {
        await connection.close();
        await manager.revokeKey(minted.data.id);
      }
    }
  });

  it("marks each tool that can send something outside the instance as reaching outside it, and no other tool", async () => {
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const manager = new MarfaClient({ baseUrl: apiUrl, apiKey: management });
    const label = `${ctx.source}-open-world`;
    const minted = await manager.createKey({
      label,
      source: label,
      permissions: Object.keys(ADMIN_TOOLS_BY_PERMISSION),
      type_permissions: {},
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const everyAdmin = await connectMcp(
      apiUrl,
      minted.data.key,
      "2026-07-28",
      "/mcp/admin",
    );
    const admin = await connectMcp(
      apiUrl,
      await keyWith(
        "open-world-writer",
        { "*": "write" },
        {
          permissions: ["schema.write", "audit.read", "webhooks.manage"],
          metadata_permissions: { "*": "write" },
        },
      ),
      "2026-07-28",
      "/mcp/admin",
    );
    const schema = await connectMcp(
      apiUrl,
      await schemaKey("open-world-schema"),
      "2026-07-28",
      "/mcp/schema",
    );
    const outward = [
      "marfa_change_settings",
      "marfa_create",
      "marfa_maintain",
      "marfa_manage_webhook",
      "marfa_remove_file_copy",
      "marfa_restore_backup",
      "marfa_take_backup",
      "marfa_update_server",
    ];
    try {
      const seen = new Set<string>();
      for (const connection of [admin, everyAdmin, schema]) {
        const { tools } = await connection.client.listTools();
        for (const tool of tools) {
          seen.add(tool.name);
          expect(tool.annotations?.openWorldHint, tool.name).toBe(
            outward.includes(tool.name),
          );
        }
      }
      // The witness: every outward tool was listed and judged.
      for (const name of outward) {
        expect(seen.has(name), name).toBe(true);
      }
    } finally {
      await admin.close();
      await everyAdmin.close();
      await schema.close();
    }
  });
});

type Path = "/mcp" | "/mcp/schema" | "/mcp/admin";

async function everyEndpoint(
  label: string,
): Promise<Record<Path, McpConnection[]>> {
  const management = process.env.MARFA_MANAGEMENT_KEY;
  if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
  const manager = new MarfaClient({ baseUrl: apiUrl, apiKey: management });
  const minted = await manager.createKey({
    label: `${ctx.source}-${label}-owner`,
    source: `${ctx.source}-${label}-owner`,
    permissions: Object.keys(ADMIN_TOOLS_BY_PERMISSION),
    type_permissions: {},
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  const writer = await keyWith(
    `${label}-writer`,
    { "*": "write" },
    {
      permissions: ["schema.write", "audit.read", "webhooks.manage"],
      metadata_permissions: { "*": "write" },
    },
  );
  const at = (key: string, path: Path) =>
    connectMcp(apiUrl, key, "2026-07-28", path);
  return {
    "/mcp": [await at(writer, "/mcp")],
    "/mcp/schema": [await at(writer, "/mcp/schema")],
    "/mcp/admin": [
      await at(writer, "/mcp/admin"),
      await at(minted.data.key, "/mcp/admin"),
    ],
  };
}

async function closeAll(endpoints: Record<Path, McpConnection[]>) {
  for (const connection of Object.values(endpoints).flat()) {
    await connection.close();
  }
}

describe("what a client is told about the tools", () => {
  const READS = [
    "marfa_apps",
    "marfa_audit",
    "marfa_backups",
    "marfa_connectors",
    "marfa_files",
    "marfa_find",
    "marfa_get",
    "marfa_health",
    "marfa_keys",
    "marfa_overview",
    "marfa_read_rows",
    "marfa_search_docs",
    "marfa_settings",
    "marfa_sign_ins",
    "marfa_sources",
    "marfa_trash",
    "marfa_webhooks",
  ];
  const DESTRUCTIVE = [
    "marfa_adopt_backup_folder",
    "marfa_app_data",
    "marfa_bulk_save",
    "marfa_delete",
    "marfa_delete_connector",
    "marfa_end_sign_in",
    "marfa_maintain",
    "marfa_manage_key",
    "marfa_manage_webhook",
    "marfa_move_items",
    "marfa_narrow_app",
    "marfa_purge",
    "marfa_remove_file_copy",
    "marfa_restore_backup",
    "marfa_retire_endpoint",
    "marfa_revoke_key",
    "marfa_save_type",
    "marfa_save_view",
    "marfa_transfer",
    "marfa_update",
    "marfa_update_server",
    "marfa_write_rows",
  ];
  const ADDITIVE = [
    "marfa_create",
    "marfa_export",
    "marfa_import",
    "marfa_make_endpoint",
    "marfa_take_backup",
  ];
  const IDEMPOTENT = ["marfa_name_source", "marfa_rename_sign_in"];
  const DESTRUCTIVE_IDEMPOTENT = ["marfa_change_settings"];

  it("annotates every tool with the four hints its kind of tool gives it", async () => {
    const endpoints = await everyEndpoint("hints");
    try {
      const hints = new Map<string, Record<string, unknown>>();
      for (const connection of Object.values(endpoints).flat()) {
        const { tools } = await connection.client.listTools();
        for (const tool of tools) {
          hints.set(tool.name, { ...tool.annotations });
        }
      }
      // The witness: every tool of every kind was listed, and none of another kind.
      expect([...hints.keys()].sort()).toEqual(
        [
          ...READS,
          ...DESTRUCTIVE,
          ...ADDITIVE,
          ...IDEMPOTENT,
          ...DESTRUCTIVE_IDEMPOTENT,
        ].sort(),
      );
      for (const [name, given] of hints) {
        for (const hint of [
          "readOnlyHint",
          "destructiveHint",
          "idempotentHint",
          "openWorldHint",
        ]) {
          expect(typeof given[hint], `${name} ${hint}`).toBe("boolean");
        }
        const [readOnly, destructive, idempotent] = READS.includes(name)
          ? [true, false, true]
          : DESTRUCTIVE.includes(name)
            ? [false, true, false]
            : ADDITIVE.includes(name)
              ? [false, false, false]
              : DESTRUCTIVE_IDEMPOTENT.includes(name)
                ? [false, true, true]
                : [false, false, true];
        expect(
          [given.readOnlyHint, given.destructiveHint, given.idempotentHint],
          name,
        ).toEqual([readOnly, destructive, idempotent]);
      }
    } finally {
      await closeAll(endpoints);
    }
  });

  it("gives each endpoint instructions of at most 512 characters that name only tools it lists", async () => {
    const endpoints = await everyEndpoint("instructions");
    try {
      const seen = new Set<string>();
      for (const [path, connections] of Object.entries(endpoints)) {
        const instructions = connections[0]!.client.getInstructions() ?? "";
        seen.add(instructions);
        expect(instructions.length, path).toBeGreaterThan(0);
        expect(instructions.length, path).toBeLessThanOrEqual(512);
        const listed: string[] = [];
        for (const connection of connections) {
          expect(connection.client.getInstructions(), path).toBe(instructions);
          listed.push(...(await toolNames(connection)));
        }
        const named = instructions.match(/marfa_[a-z_]+/g) ?? [];
        expect(named.length, path).toBeGreaterThan(0);
        for (const name of named) {
          expect(listed, `${path} names ${name}`).toContain(name);
        }
        if (path === "/mcp/admin") {
          expect(instructions).toMatch(/preview first/);
          expect(instructions).toMatch(/only once they agree/);
        }
      }
      expect(seen.size).toBe(3);
    } finally {
      await closeAll(endpoints);
    }
  });

  it("names the page where the owner adds a passkey or changes the password in the sign-ins tool, and that page answers", async () => {
    const endpoints = await everyEndpoint("owner-page");
    const admin = endpoints["/mcp/admin"][1]!;
    try {
      const listed = toolResult(await callTool(admin, "marfa_sign_ins", {}));
      const page = new URL(listed.owner_page as string);
      expect(page.pathname).toBe("/auth/owner/passkeys");
      expect(String(listed.owner_page_offers)).toContain(
        "marfa owner password",
      );
      const answered = await fetch(new URL(page.pathname, apiUrl), {
        redirect: "manual",
      });
      await answered.body?.cancel();
      expect([200, 302, 303]).toContain(answered.status);
      const missing = await fetch(new URL("/auth/owner/no-such-page", apiUrl), {
        redirect: "manual",
      });
      await missing.body?.cancel();
      expect(missing.status).toBe(404);
    } finally {
      await closeAll(endpoints);
    }
  });
});

describe("a tool the endpoint does not list to the credential", () => {
  it("answers Unknown tool to a call of an admin tool the credential is not offered, where a credential offered it runs it", async () => {
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const manager = new MarfaClient({ baseUrl: apiUrl, apiKey: management });
    const label = `${ctx.source}-unlisted`;
    const minted = await manager.createKey({
      label,
      source: label,
      permissions: ["items.purge"],
      type_permissions: {},
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const purger = await connectMcp(
      apiUrl,
      minted.data.key,
      "2026-07-28",
      "/mcp/admin",
    );
    const owner = await connectMcp(
      apiUrl,
      management,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      // The witness: a credential offered the tool runs it.
      toolResult(await callTool(owner, "marfa_settings", {}));
      expect(await toolNames(purger)).not.toContain("marfa_settings");
      await expect(callTool(purger, "marfa_settings", {})).rejects.toThrow(
        /Unknown tool: marfa_settings/,
      );
    } finally {
      await purger.close();
      await owner.close();
    }
  });
});

describe("the owner-task tools' annotations", () => {
  it("marks narrowing an app, purging, deleting a connector, retiring an endpoint, ending a sign-in, removing a copy of a file, adopting the backup folder, restoring a backup, the maintenance tool and changing settings as destructive, the other owner-task changes as not, and each listing tool as read-only", async () => {
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const admin = await connectMcp(
      apiUrl,
      management,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const { tools } = await admin.client.listTools();
      const hints = new Map(tools.map((tool) => [tool.name, tool.annotations]));
      for (const name of [
        "marfa_narrow_app",
        "marfa_purge",
        "marfa_delete_connector",
        "marfa_retire_endpoint",
        "marfa_end_sign_in",
        "marfa_remove_file_copy",
        "marfa_adopt_backup_folder",
        "marfa_restore_backup",
        "marfa_maintain",
        "marfa_change_settings",
      ]) {
        expect(hints.get(name)?.destructiveHint, name).toBe(true);
        expect(hints.get(name)?.readOnlyHint, name).toBe(false);
      }
      for (const name of [
        "marfa_take_backup",
        "marfa_make_endpoint",
        "marfa_rename_sign_in",
      ]) {
        expect(hints.get(name)?.destructiveHint, name).toBe(false);
        expect(hints.get(name)?.readOnlyHint, name).toBe(false);
      }
      for (const name of [
        "marfa_settings",
        "marfa_trash",
        "marfa_apps",
        "marfa_backups",
        "marfa_connectors",
        "marfa_files",
        "marfa_sign_ins",
      ]) {
        expect(hints.get(name)?.readOnlyHint, name).toBe(true);
      }
    } finally {
      await admin.close();
    }
  });
});

describe("marfa_revoke_key", () => {
  let admin: McpConnection;

  beforeAll(async () => {
    admin = await connectMcp(
      apiUrl,
      await keyWith("revoker", {}, { permissions: ["keys.mint"] }),
      "2026-07-28",
      "/mcp/admin",
    );
  });

  afterAll(async () => {
    await admin?.close();
  });

  async function target(label: string): Promise<{ id: string; key: string }> {
    const made = toolResult(
      await callTool(admin, "marfa_manage_key", {
        action: "make",
        label: `${ctx.source}-${label}`,
        source: `${ctx.source}-${label}`,
      }),
    );
    const id = (made.key as { id: string }).id;
    trackKey(ctx, id);
    return { id, key: made.secret as string };
  }

  async function works(key: string): Promise<boolean> {
    const response = await fetch(new URL("/keys/current", apiUrl), {
      headers: { Authorization: `Bearer ${key}` },
    });
    await response.body?.cancel();
    return response.status === 200;
  }

  it("revokes nothing when called without a confirmation", async () => {
    const { id, key } = await target("revoke-preview");
    const preview = toolResult(
      await callTool(admin, "marfa_revoke_key", { id }),
    );
    expect(preview.key).toMatchObject({ id });
    expect(typeof preview.confirm).toBe("string");
    expect(await works(key)).toBe(true);
  });

  it("revokes the key with the confirmation the preview gave", async () => {
    const { id, key } = await target("revoke-confirmed");
    const preview = toolResult(
      await callTool(admin, "marfa_revoke_key", { id }),
    );
    const done = toolResult(
      await callTool(admin, "marfa_revoke_key", {
        id,
        confirm: preview.confirm,
      }),
    );
    expect(done.revoked).toBe(id);
    expect(await works(key)).toBe(false);
  });

  it("refuses a revoke confirmation another credential got", async () => {
    const { id, key } = await target("revoke-replayed");
    const preview = toolResult(
      await callTool(admin, "marfa_revoke_key", { id }),
    );
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const other = await connectMcp(
      apiUrl,
      management,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const error = toolError(
        await callTool(other, "marfa_revoke_key", {
          id,
          confirm: preview.confirm,
        }),
      );
      expect(error.code).toBe("confirmation_stale");
      expect(error.key).toMatchObject({ id });
    } finally {
      await other.close();
    }
    expect(await works(key)).toBe(true);
  });
});

describe("marfa_manage_webhook", () => {
  let key: string;
  let owner: MarfaClient;
  let admin: McpConnection;

  beforeAll(async () => {
    key = await keyWith("hooks", {}, { permissions: ["webhooks.manage"] });
    owner = new MarfaClient({ baseUrl: apiUrl, apiKey: key });
    admin = await connectMcp(apiUrl, key, "2026-07-28", "/mcp/admin");
  });

  afterAll(async () => {
    await admin?.close();
  });

  function address(path: string): string {
    return `http://127.0.0.1:9/${ctx.runId}/${path}`;
  }

  async function hookIds(): Promise<string[]> {
    const listed = await owner.listWebhooks();
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    return listed.data.data.map((hook) => hook.id);
  }

  async function made(path: string): Promise<string> {
    const args = {
      action: "make",
      url: address(path),
      events: ["item.created"],
    };
    const preview = toolResult(
      await callTool(admin, "marfa_manage_webhook", args),
    );
    const done = toolResult(
      await callTool(admin, "marfa_manage_webhook", {
        ...args,
        confirm: preview.confirm,
      }),
    );
    const id = (done.webhook as { id: string }).id;
    trackWebhook(ctx, id, owner);
    return id;
  }

  it("makes and changes no webhook when called without a confirmation", async () => {
    const id = await made("preview-change");
    const before = await hookIds();
    const make = toolResult(
      await callTool(admin, "marfa_manage_webhook", {
        action: "make",
        url: address("preview-make"),
        events: ["item.created", "edge.created"],
        type_filter: "core.note",
      }),
    );
    expect(make.preview).toMatchObject({
      url: address("preview-make"),
      host: "127.0.0.1:9",
      events: ["item.created", "edge.created"],
      type_filter: "core.note",
    });
    expect(typeof make.confirm).toBe("string");

    const change = toolResult(
      await callTool(admin, "marfa_manage_webhook", {
        action: "change",
        id,
        events: ["item.updated"],
      }),
    );
    expect(change.preview).toMatchObject({ id, events: ["item.updated"] });
    expect(await hookIds()).toEqual(before);
    const stored = await owner.getWebhook(id);
    expect(stored.data.events).toEqual(["item.created"]);
  });

  it("makes a webhook with the confirmation the preview gave", async () => {
    const before = await hookIds();
    const id = await made("confirmed");
    expect(await hookIds()).toEqual([...before, id]);
    const stored = await owner.getWebhook(id);
    expect(stored.data).toMatchObject({
      url: address("confirmed"),
      events: ["item.created"],
      active: true,
    });
  });

  it("makes one webhook for a confirmation, however often it is sent", async () => {
    const before = await hookIds();
    const args = {
      action: "make",
      url: address("once"),
      events: ["item.created"],
    };
    const preview = toolResult(
      await callTool(admin, "marfa_manage_webhook", args),
    );
    expect(preview.preview).toMatchObject({ active: true });
    const done = toolResult(
      await callTool(admin, "marfa_manage_webhook", {
        ...args,
        confirm: preview.confirm,
      }),
    );
    const id = (done.webhook as { id: string }).id;
    trackWebhook(ctx, id, owner);
    const again = toolError(
      await callTool(admin, "marfa_manage_webhook", {
        ...args,
        confirm: preview.confirm,
      }),
    );
    expect(again.code).toBe("confirmation_stale");
    expect(await hookIds()).toEqual([...before, id]);
  });

  it("refuses a webhook confirmation once where it posts or what it sends changed", async () => {
    const before = await hookIds();
    const args = {
      action: "make",
      url: address("previewed"),
      events: ["item.created"],
    };
    const preview = toolResult(
      await callTool(admin, "marfa_manage_webhook", args),
    );
    const moved = toolError(
      await callTool(admin, "marfa_manage_webhook", {
        ...args,
        url: address("elsewhere"),
        confirm: preview.confirm,
      }),
    );
    expect(moved.code).toBe("confirmation_stale");
    expect(moved.preview).toMatchObject({ url: address("elsewhere") });
    expect(await hookIds()).toEqual(before);

    const id = await made("changed-under");
    const change = {
      action: "change",
      id,
      url: address("changed-to"),
    };
    const changePreview = toolResult(
      await callTool(admin, "marfa_manage_webhook", change),
    );
    const { data: held } = await owner.getWebhook(id);
    const patched = await fetch(new URL(`/webhooks/${id}`, apiUrl), {
      method: "PATCH",
      headers: {
        Authorization: `Bearer ${key}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        events: ["item.updated"],
        version: held.version,
      }),
    });
    expect(patched.status).toBe(200);
    await patched.body?.cancel();
    const stale = toolError(
      await callTool(admin, "marfa_manage_webhook", {
        ...change,
        confirm: changePreview.confirm,
      }),
    );
    expect(stale.code).toBe("confirmation_stale");
    expect(stale.preview).toMatchObject({ events: ["item.updated"] });
    const stored = await owner.getWebhook(id);
    expect(stored.data.url).toBe(address("changed-under"));
  });

  it("refuses a webhook confirmation another credential got", async () => {
    const before = await hookIds();
    const args = {
      action: "make",
      url: address("replayed"),
      events: ["item.created"],
    };
    const preview = toolResult(
      await callTool(admin, "marfa_manage_webhook", args),
    );
    const management = process.env.MARFA_MANAGEMENT_KEY;
    if (!management) throw new Error("MARFA_MANAGEMENT_KEY is required");
    const other = await connectMcp(
      apiUrl,
      management,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const error = toolError(
        await callTool(other, "marfa_manage_webhook", {
          ...args,
          confirm: preview.confirm,
        }),
      );
      expect(error.code).toBe("confirmation_stale");
    } finally {
      await other.close();
    }
    expect(await hookIds()).toEqual(before);
  });

  it("pauses and deletes a webhook in one call", async () => {
    const id = await made("one-step");
    const paused = toolResult(
      await callTool(admin, "marfa_manage_webhook", {
        action: "change",
        id,
        active: false,
      }),
    );
    expect(paused.webhook).toMatchObject({ id, active: false });
    const deleted = toolResult(
      await callTool(admin, "marfa_manage_webhook", { action: "delete", id }),
    );
    expect(deleted.deleted).toBe(id);
    expect(await hookIds()).not.toContain(id);
  });

  it("replaces a webhook's secret in one call, answering the new one", async () => {
    const id = await made("replaced");
    const replace = async (more: Record<string, unknown> = {}) =>
      callTool(admin, "marfa_manage_webhook", {
        action: "replace_secret",
        id,
        ...more,
      });
    const first = toolResult(await replace()).webhook as {
      id: string;
      secret: string;
      version: number;
    };
    expect(first).toMatchObject({ id, version: 2 });
    expect(first.secret).toMatch(/^[0-9a-f]{64}$/);

    for (const more of [
      { url: "https://example.com/elsewhere" },
      { events: ["item.updated"] },
      { type_filter: null },
      { active: false },
      { confirm: "token" },
    ]) {
      const refused = await replace(more);
      expect(toolError(refused).code, JSON.stringify(more)).toBe(
        "validation_error",
      );
    }
    const second = toolResult(await replace()).webhook as {
      secret: string;
      version: number;
    };
    expect(second.version, "nothing refused had changed it").toBe(3);
    expect(second.secret).not.toBe(first.secret);
  });
});

describe("marfa_move_items", () => {
  let schema: McpConnection;
  let key: string;
  let from: string;
  let to: string;

  beforeAll(async () => {
    // webhooks.manage, so a webhook the mover makes is one its move may change.
    key = await keyWith(
      "mover",
      { "*": "write" },
      {
        permissions: ["schema.write", "webhooks.manage"],
        metadata_permissions: { "*": "write" },
      },
    );
    schema = await connectMcp(apiUrl, key, "2026-07-28", "/mcp/schema");
    const owner = new MarfaClient({ baseUrl: apiUrl, apiKey: key });
    from = `user.mcp-lead-${ctx.runId}`;
    to = `user.mcp-contact-${ctx.runId}`;
    for (const id of [to, from]) {
      toolResult(
        await callTool(schema, "marfa_save_type", {
          action: "register",
          id,
          fields: { title: { type: "string" } },
        }),
      );
      trackType(ctx, id, owner);
    }
  });

  afterAll(async () => {
    await schema?.close();
  });

  async function lead(title: string): Promise<string> {
    const made = await client.createItem({ type: from, properties: { title } });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    return made.data.item.id;
  }

  async function typeOf(id: string): Promise<string | undefined> {
    const read = await client.getItem(id);
    return read.ok ? read.data.item.type : undefined;
  }

  it("moves nothing when called without a confirmation, and refuses a confirmation when what would move changed", async ({
    signal,
  }) => {
    const first = await lead("Ada");
    const preview = toolResult(
      await callTool(schema, "marfa_move_items", { from, to }),
    );
    expect(preview).toMatchObject({ matched: 1, ids: [first] });
    expect(await typeOf(first)).toBe(from);

    const second = await lead("Grace");
    const error = toolError(
      await callTool(schema, "marfa_move_items", {
        from,
        to,
        confirm: preview.confirm,
      }),
    );
    expect(error.code).toBe("confirmation_stale");
    expect(error.matched).toBe(2);
    expect(await typeOf(first)).toBe(from);

    // The witness: the confirmation the new preview gave moves both.
    const started = toolResult(
      await callTool(schema, "marfa_move_items", {
        from,
        to,
        confirm: error.confirm,
      }),
    );
    const job = started.job as { id: string };
    const status = await pollUntil(
      "the move's job to end",
      async () => {
        const progress = toolResult(
          await callTool(schema, "marfa_move_items", { job_id: job.id }),
        );
        const now = (progress.job as { status: string }).status;
        return now === "completed" || now === "failed" ? now : undefined;
      },
      signal,
    );
    expect(status).toBe("completed");
    expect(await typeOf(first)).toBe(to);
    expect(await typeOf(second)).toBe(to);
  });

  it("refuses a move confirmation once a setting names the type after the preview", async () => {
    const left = await lead("Hedy");
    const preview = toolResult(
      await callTool(schema, "marfa_move_items", { from, to }),
    );
    expect(preview.settings).toEqual([]);

    const made = await fetch(new URL("/webhooks", apiUrl), {
      method: "POST",
      headers: {
        Authorization: `Bearer ${key}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        url: `http://127.0.0.1:9/${ctx.runId}/move`,
        events: ["item.created"],
        type_filter: from,
      }),
    });
    expect(made.status).toBe(201);
    const hook = (await made.json()) as { id: string };
    trackWebhook(
      ctx,
      hook.id,
      new MarfaClient({ baseUrl: apiUrl, apiKey: key }),
    );

    const error = toolError(
      await callTool(schema, "marfa_move_items", {
        from,
        to,
        confirm: preview.confirm,
      }),
    );
    expect(error.code).toBe("confirmation_stale");
    expect(error.settings).not.toEqual([]);
    expect(await typeOf(left)).toBe(from);
  });
});

describe("a tool call keeps the rules of the API operation it makes", () => {
  async function api(
    key: string,
    method: string,
    path: string,
    body?: unknown,
  ): Promise<{ status: number; error: Record<string, unknown> }> {
    const response = await fetch(new URL(path, apiUrl), {
      method,
      headers: {
        Authorization: `Bearer ${key}`,
        "Content-Type": "application/json",
      },
      ...(body !== undefined && { body: JSON.stringify(body) }),
    });
    const answer = (await response.json()) as {
      error: Record<string, unknown>;
    };
    return { status: response.status, error: answer.error };
  }

  it("refuses marfa_create for a type the credential only reads, as POST /items does", async () => {
    const key = await keyWith("reads-bookmarks", {
      "core.note": "write",
      "core.bookmark": "read",
    });
    const tools = await connectMcp(apiUrl, key);
    try {
      const properties = {
        title: "Marfa",
        url: `https://example.com/${ctx.runId}`,
      };
      const direct = await api(key, "POST", "/items", {
        type: "core.bookmark",
        properties,
      });
      expect(direct.status).toBe(403);
      const refused = toolError(
        await callTool(tools, "marfa_create", {
          type: "core.bookmark",
          properties,
        }),
      );
      expect(refused.code).toBe(direct.error.code);
      expect(refused.code).toBe("type_not_permitted");
      // The witness: a type the credential writes is created.
      const made = toolResult(
        await callTool(tools, "marfa_create", {
          type: "core.note",
          properties: { body: "allowed" },
        }),
      );
      trackItem(ctx, made.id as string);
    } finally {
      await tools.close();
    }
  });

  it("refuses a change that needs schema.write at /mcp/schema, as PUT /types/{id} does", async () => {
    const id = `user.mcp-rules-${ctx.runId}`;
    const owner = await keyWith(
      "schema-owner",
      { "*": "write" },
      { permissions: ["schema.write"], metadata_permissions: { "*": "write" } },
    );
    const registered = await api(owner, "POST", "/types", {
      id,
      label: "Rules",
      fields: { title: { type: "string" }, note: { type: "string" } },
    });
    expect(registered.status).toBe(201);
    trackType(ctx, id, new MarfaClient({ baseUrl: apiUrl, apiKey: owner }));

    const key = await keyWith(
      "metadata-only",
      { "*": "write" },
      { metadata_permissions: { "*": "write" } },
    );
    const tools = await connectMcp(apiUrl, key, "2026-07-28", "/mcp/schema");
    try {
      expect(await toolNames(tools)).toContain("marfa_save_type");
      const { data: held } = await new MarfaClient({
        baseUrl: apiUrl,
        apiKey: key,
      }).getType(id);
      const direct = await api(key, "PUT", `/types/${id}`, {
        label: "Rules",
        fields: { title: { type: "string" } },
        revision: held.revision,
      });
      expect(direct.status).toBe(403);
      const refused = toolError(
        await callTool(tools, "marfa_save_type", {
          action: "change",
          id,
          fields: { note: null },
        }),
      );
      expect(refused.code).toBe(direct.error.code);
      expect(refused.code).toBe("forbidden");
      expect(refused.details).toEqual(direct.error.details);
      // The witness: the same key may add an optional field, which needs no schema.write.
      toolResult(
        await callTool(tools, "marfa_save_type", {
          action: "change",
          id,
          fields: { extra: { type: "string" } },
        }),
      );
    } finally {
      await tools.close();
    }
  });

  it("refuses marfa_revoke_key for a key beyond its credential's reach, as DELETE /keys/{id} does", async () => {
    const minter = await keyWith(
      "mint-only",
      {},
      { permissions: ["keys.mint"] },
    );
    await keyWith("beyond-reach", { "*": "write" });
    const listed = await client.listKeys();
    const target = listed.ok
      ? listed.data.data.find((entry) => entry.label.endsWith("beyond-reach"))
      : undefined;
    expect(target).toBeDefined();
    const tools = await connectMcp(apiUrl, minter, "2026-07-28", "/mcp/admin");
    try {
      const direct = await api(minter, "DELETE", `/keys/${target!.id}`);
      expect(direct.status).toBe(404);
      const refused = toolError(
        await callTool(tools, "marfa_revoke_key", { id: target!.id }),
      );
      expect(refused.code).toBe(direct.error.code);
      expect(refused.code).toBe("key_not_found");
      expect(refused.message).toBe(direct.error.message);
      // The witness: the key is there, and the management credential may revoke it.
      expect((await client.revokeKey(target!.id)).ok).toBe(true);
    } finally {
      await tools.close();
    }
  });
});
