import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import {
  BOOKS,
  bookType,
  clientOf,
  itemsOf,
  settled,
  sourceOf,
  start,
} from "../../utils/transfers.js";

// A server of its own: a transfer is queued behind every other one on the instance.
let server: FreshServer;
let owner: MarfaClient;
let schema: McpConnection;
let book: string;
let counter = 0;

const name = (label: string): string => `${label}-${String((counter += 1))}`;

beforeAll(async () => {
  server = await bootFreshServer("mcp-transfers");
  owner = clientOf(server);
  book = await bookType(owner, "mcp-book");
  schema = await connectMcp(
    server.apiUrl,
    server.workingKey,
    "2026-07-28",
    "/mcp/schema",
  );
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await schema?.close();
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const importOf = (as: string) => ({
  content: BOOKS,
  format: "csv",
  type: book,
  name: as,
  match_key: "ID",
});

async function previewed(as: string): Promise<Record<string, unknown>> {
  const answer = toolResult(
    await callTool(schema, "marfa_import", importOf(as)),
  );
  return answer.transfer as Record<string, unknown>;
}

describe("marfa_import", () => {
  it("reads inline content, saves no item, and answers the transfer's ID with its preview", async () => {
    const as = name("preview");
    const answer = toolResult(
      await callTool(schema, "marfa_import", importOf(as)),
    );
    const transfer = answer.transfer as {
      id: string;
      phase: string;
      preview: { counts: { new: number } };
    };
    expect(transfer.phase).toBe("previewed");
    expect(transfer.id).toMatch(/^[0-9a-f-]{36}$/);
    expect(transfer.preview.counts.new).toBe(2);
    expect(answer.next).toContain("marfa_transfer");
    expect(answer.next).toContain("confirm");
    expect(await itemsOf(owner, book, sourceOf(book, as))).toHaveLength(0);
  });

  it("refuses a call that names confirm", async () => {
    const refused = toolError(
      await callTool(schema, "marfa_import", {
        ...importOf(name("confirm")),
        confirm: true,
      }),
    );
    expect(refused.code).toBe("validation_error");
  });
});

describe("marfa_transfer", () => {
  it("writes what a previewed import showed when called with confirm, and reads the same report by ID", async () => {
    const as = name("confirmed");
    const transfer = await previewed(as);
    expect(await itemsOf(owner, book, sourceOf(book, as))).toHaveLength(0);
    const confirmed = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: transfer.id,
        action: "confirm",
      }),
    ).transfer as { phase: string; report: { created: number } };
    expect(confirmed.phase).toBe("completed");
    expect(confirmed.report.created).toBe(2);
    expect(await itemsOf(owner, book, sourceOf(book, as))).toHaveLength(2);
    const read = toolResult(
      await callTool(schema, "marfa_transfer", { id: transfer.id }),
    ).transfer as { report: { created: number } };
    expect(read.report.created).toBe(2);
  });

  it("stops a previewed import when called with cancel", async () => {
    const as = name("canceled");
    const transfer = await previewed(as);
    const canceled = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: transfer.id,
        action: "cancel",
      }),
    ).transfer as { phase: string };
    expect(canceled.phase).toBe("canceled");
    expect(await itemsOf(owner, book, sourceOf(book, as))).toHaveLength(0);
  });

  it("answers transfer_not_found to a credential that did not start the transfer", async () => {
    const transfer = await previewed(name("another"));
    const manager = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const minted = await manager.createKey({
      label: "mcp-transfers-other",
      source: "mcp-transfers-other",
      permissions: [],
      type_permissions: { [book]: "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    const other = await connectMcp(
      server.apiUrl,
      minted.data.key,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      for (const action of ["read", "confirm", "cancel"]) {
        const refused = toolError(
          await callTool(other, "marfa_transfer", { id: transfer.id, action }),
        );
        expect(refused.code, action).toBe("transfer_not_found");
      }
      // The witness: the key that started it reads it.
      const read = toolResult(
        await callTool(schema, "marfa_transfer", { id: transfer.id }),
      ).transfer as { phase: string };
      expect(read.phase).toBe("previewed");
    } finally {
      await other.close();
      await manager.revokeKey(minted.data.id);
    }
  });
});

describe("marfa_export", () => {
  it("answers a file that fits in the answer inline", async ({ signal }) => {
    const as = name("inline");
    const made = await start(owner, { ...importOf(as), confirm: true });
    await settled(owner, made.id, ["completed"], signal);
    const answer = toolResult(
      await callTool(schema, "marfa_export", { format: "csv", type: book }),
    );
    const file = answer.file as { content: string; name: string };
    expect(file.content).toContain("Dune");
    expect(file.content).toContain("Emma");
    expect((answer.transfer as { phase: string }).phase).toBe("completed");
    expect(answer.next).toContain("file.content");
  });

  it("leaves a file too large for the answer with its transfer, and says how to read it", async ({
    signal,
  }) => {
    const as = name("large");
    const rows = Array.from(
      { length: 400 },
      (_, at) => `${String(at)},${"x".repeat(120)},Someone,2000`,
    );
    const made = await start(owner, {
      content: ["ID,Title,Author,Year", ...rows].join("\n"),
      format: "csv",
      type: book,
      name: as,
      match_key: "ID",
      confirm: true,
    });
    await settled(owner, made.id, ["completed"], signal);
    const answer = toolResult(
      await callTool(schema, "marfa_export", { format: "csv", type: book }),
    );
    const id = (answer.transfer as { id: string }).id;
    const file = answer.file as { content?: string; size_bytes: number };
    expect(file.content).toBeUndefined();
    expect(file.size_bytes).toBeGreaterThan(40_000);
    expect(answer.next).toContain(`GET /transfers/${id}/file`);
    const read = await fetch(new URL(`/transfers/${id}/file`, server.apiUrl), {
      headers: { Authorization: `Bearer ${server.workingKey}` },
    });
    expect(read.status).toBe(200);
    expect((await read.arrayBuffer()).byteLength).toBe(file.size_bytes);
  });
});
