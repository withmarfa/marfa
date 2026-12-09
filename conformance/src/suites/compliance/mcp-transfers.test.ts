import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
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
  toolNames,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import {
  BOOKS,
  bookType,
  clientOf,
  endedExport,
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
// An instance holds only a few open transfers, so each test cancels the previews it leaves.
const opened = new Set<string>();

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

afterEach(async () => {
  for (const id of opened) await owner.cancelTransfer(id);
  opened.clear();
});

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
  const transfer = answer.transfer as Record<string, unknown>;
  opened.add(transfer.id as string);
  return transfer;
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
    opened.add(transfer.id);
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

  it("refuses a call that sends content with an encoding, and starts no transfer", async () => {
    const open = async (): Promise<number> =>
      (
        toolResult(await callTool(schema, "marfa_transfer", { action: "list" }))
          .data as unknown[]
      ).length;
    const before = await open();
    const refused = toolError(
      await callTool(schema, "marfa_import", {
        ...importOf(name("encoded")),
        encoding: "windows-1252",
      }),
    );
    expect(refused.code).toBe("validation_error");
    expect(refused.message).toContain("content");
    expect(refused.message).toContain("encoding");
    expect(await open()).toBe(before);
    // The witness: the same call with no encoding starts a transfer.
    await previewed(name("unencoded"));
    expect(await open()).toBe(before + 1);
  });

  it("answers a tool error that carries the transfer for an import that fails", async () => {
    const failed = toolError(
      await callTool(schema, "marfa_import", {
        ...importOf(name("repeated")),
        content: "ID,ID\n1,2\n",
      }),
    );
    expect(failed.code).toBe("transfer_failed");
    const transfer = failed.transfer as { id: string; phase: string };
    expect(transfer.phase).toBe("failed");
    expect(failed.transfer_id).toBe(transfer.id);
    const read = toolError(
      await callTool(schema, "marfa_transfer", { id: transfer.id }),
    );
    expect(read.code).toBe("transfer_failed");
    expect(read.transfer_id).toBe(transfer.id);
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

  it("cuts a report's undo lists to fit the answer and counts what it left out, while the API holds them all", async ({
    signal,
  }) => {
    const type = await bookType(owner, "mcp-undo");
    const rows = Array.from(
      { length: 1200 },
      (_, at) => `${String(at)},Title ${String(at)},Someone,2000`,
    );
    const previewedAs = toolResult(
      await callTool(schema, "marfa_import", {
        content: ["ID,Title,Author,Year", ...rows].join("\n"),
        format: "csv",
        type,
        name: "undo",
        match_key: "ID",
      }),
    ).transfer as { id: string };
    opened.add(previewedAs.id);
    const answer = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: previewedAs.id,
        action: "confirm",
      }),
    );
    expect(JSON.stringify(answer).length).toBeLessThan(40_000);
    const undo = (
      answer.transfer as {
        report: { undo: Record<string, unknown> };
      }
    ).report.undo;
    const kept = (undo.created_items as string[]).length;
    expect(kept).toBeGreaterThan(0);
    expect(kept).toBeLessThan(1200);
    expect(kept + (undo.created_items_left_out as number)).toBe(1200);
    expect(answer.next).toContain(`GET /transfers/${previewedAs.id}`);
    // The witness: the API holds every ID.
    const whole = await owner.getTransfer(previewedAs.id);
    expect(whole.status).toBe(200);
    const held = (
      whole.data as unknown as {
        report: { undo: { created_items: string[] } };
      }
    ).report.undo.created_items;
    expect(held).toHaveLength(1200);
    await settled(owner, previewedAs.id, ["completed"], signal);
  });

  it("answers transfer_not_found to a credential that did not start the transfer", async () => {
    const transfer = await previewed(name("another"));
    const minted = await owner.createKey({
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
      await owner.revokeKey(minted.data.id);
    }
  });

  it("lists the transfers still open, and no longer a canceled one", async () => {
    const kept = await previewed(name("listed-kept"));
    const dropped = await previewed(name("listed-dropped"));
    const idsOf = async (): Promise<string[]> =>
      (
        toolResult(await callTool(schema, "marfa_transfer", { action: "list" }))
          .data as { id: string }[]
      ).map((entry) => entry.id);
    expect(await idsOf()).toEqual(
      expect.arrayContaining([kept.id as string, dropped.id as string]),
    );
    await callTool(schema, "marfa_transfer", {
      id: dropped.id,
      action: "cancel",
    });
    const left = await idsOf();
    expect(left).toContain(kept.id);
    expect(left).not.toContain(dropped.id);
  });

  it("says what a canceled transfer saved, and that a transfer that had ended was not stopped", async () => {
    const canceled = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: (await previewed(name("says"))).id,
        action: "cancel",
      }),
    );
    expect((canceled.transfer as { phase: string }).phase).toBe("canceled");
    expect(canceled.next).toContain("Nothing was saved");
    const again = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: (canceled.transfer as { id: string }).id,
        action: "cancel",
      }),
    );
    expect(again.next).toContain("is canceled");
    const written = await previewed(name("says-written"));
    toolResult(
      await callTool(schema, "marfa_transfer", {
        id: written.id,
        action: "confirm",
      }),
    );
    const ended = toolResult(
      await callTool(schema, "marfa_transfer", {
        id: written.id,
        action: "cancel",
      }),
    );
    expect((ended.transfer as { phase: string }).phase).toBe("completed");
    expect(ended.next).toContain("already completed");
  });

  it("lets a credential that maintains the instance and reaches no type list and cancel another's transfer, and read or confirm none", async () => {
    const transfer = await previewed(name("maintained"));
    const operator = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const minted = await operator.createKey({
      label: "mcp-transfers-maintainer",
      source: "mcp-transfers-maintainer",
      permissions: ["instance.maintain"],
      type_permissions: {},
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    const maintainer = await connectMcp(
      server.apiUrl,
      minted.data.key,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      expect(await toolNames(maintainer)).toContain("marfa_transfer");
      const listed = toolResult(
        await callTool(maintainer, "marfa_transfer", { action: "list" }),
      ).data as { id: string; yours: boolean }[];
      expect(listed.find((entry) => entry.id === transfer.id)?.yours).toBe(
        false,
      );
      for (const action of ["read", "confirm"]) {
        const refused = toolError(
          await callTool(maintainer, "marfa_transfer", {
            id: transfer.id,
            action,
          }),
        );
        expect(refused.code, action).toBe("transfer_not_found");
      }
      const answer = toolResult(
        await callTool(maintainer, "marfa_transfer", {
          id: transfer.id,
          action: "cancel",
        }),
      );
      const canceled = answer.transfer as Record<string, unknown>;
      expect(answer.next).toContain("cannot say what the transfer saved");
      expect(canceled.phase).toBe("canceled");
      expect(canceled.yours).toBe(false);
      expect(canceled).not.toHaveProperty("preview");
      expect(canceled).not.toHaveProperty("report");
    } finally {
      await maintainer.close();
      await operator.revokeKey(minted.data.id);
    }
  });
});

// The most a file may hold and still come back in the answer.
const INLINE_BYTES = 20_000;

const rowsOf = (count: number, width: number): string =>
  [
    "ID,Title,Author,Year",
    ...Array.from(
      { length: count },
      (_, at) => `${String(at)},${"x".repeat(width)},Someone,2000`,
    ),
  ].join("\n");

async function filled(
  label: string,
  count: number,
  width: number,
  signal: AbortSignal,
): Promise<string> {
  const type = await bookType(owner, label);
  const made = await start(owner, {
    content: rowsOf(count, width),
    format: "csv",
    type,
    name: label,
    match_key: "ID",
    confirm: true,
  });
  await settled(owner, made.id, ["completed"], signal);
  return type;
}

describe("marfa_transfer reading an export", () => {
  it("answers the file of a completed export inline when it fits", async ({
    signal,
  }) => {
    const made = await owner.createExport({ format: "csv", type: book });
    expect(made.status, JSON.stringify(made.error)).toBe(202);
    await endedExport(owner, made.data.id, signal);
    const answer = toolResult(
      await callTool(schema, "marfa_transfer", { id: made.data.id }),
    );
    const file = answer.file as { content: string };
    expect(file.content).toContain("Dune");
    expect(answer.next).toContain("file.content");
  });

  it("answers the refusal of the file and the transfer withheld to a credential that lost read on the type after the export completed", async () => {
    const minted = await owner.createKey({
      label: "mcp-transfers-narrowed",
      source: "mcp-transfers-narrowed",
      permissions: [],
      type_permissions: { [book]: "read", "core.bookmark": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    const own = await connectMcp(
      server.apiUrl,
      minted.data.key,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      const made = toolResult(
        await callTool(own, "marfa_export", { format: "csv", type: book }),
      ).transfer as { id: string; phase: string };
      expect(made.phase).toBe("completed");
      // The witness: while the key reads the type, the file comes back.
      const before = toolResult(
        await callTool(own, "marfa_transfer", { id: made.id }),
      );
      expect((before.file as { content?: string }).content).toContain("Dune");
      const narrowed = await owner.updateKey(minted.data.id, {
        type_permissions: { "core.bookmark": "read" },
      });
      expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
      const refused = toolError(
        await callTool(own, "marfa_transfer", { id: made.id }),
      );
      expect(refused.code).toBe("transfer_file_not_found");
      expect(refused.transfer_id).toBe(made.id);
      expect(refused.transfer).toMatchObject({ id: made.id, withheld: true });
    } finally {
      await own.close();
      await owner.revokeKey(minted.data.id);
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

  it("answers the number of records an export wrote", async ({ signal }) => {
    const type = await filled("mcp-count", 3, 5, signal);
    const answer = toolResult(
      await callTool(schema, "marfa_export", { format: "csv", type }),
    );
    const report = (answer.transfer as { report: { records: number } }).report;
    expect(report.records).toBe(3);
  });

  it("answers a file just under 20,000 bytes inline", async ({ signal }) => {
    const type = await filled("mcp-inline-edge", 140, 55, signal);
    const answer = toolResult(
      await callTool(schema, "marfa_export", { format: "csv", type }),
    );
    const file = answer.file as { content?: string; size_bytes: number };
    expect(file.size_bytes).toBeGreaterThan(INLINE_BYTES - 4_000);
    expect(file.size_bytes).toBeLessThanOrEqual(INLINE_BYTES);
    expect(file.content).toHaveLength(file.size_bytes);
  });

  it("leaves a file over 20,000 bytes with its transfer, and says how to read it", async ({
    signal,
  }) => {
    const type = await filled("mcp-large", 200, 40, signal);
    const answer = toolResult(
      await callTool(schema, "marfa_export", { format: "csv", type }),
    );
    const id = (answer.transfer as { id: string }).id;
    const file = answer.file as { content?: string; size_bytes: number };
    expect(file.content).toBeUndefined();
    expect(file.size_bytes).toBeGreaterThan(INLINE_BYTES);
    expect(answer.next).toContain(`GET /transfers/${id}/file`);
    const read = await fetch(new URL(`/transfers/${id}/file`, server.apiUrl), {
      headers: { Authorization: `Bearer ${server.workingKey}` },
    });
    expect(read.status).toBe(200);
    expect((await read.arrayBuffer()).byteLength).toBe(file.size_bytes);
  });
});
