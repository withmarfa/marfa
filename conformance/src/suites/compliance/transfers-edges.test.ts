import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { workbook, XLSX_MIME } from "../../utils/office-documents.js";
import {
  bookType,
  clientOf,
  HOLD,
  itemsOf,
  settled,
  sourceOf,
  start,
  upload,
} from "../../utils/transfers.js";

// A server of its own: the held runner and the open-transfer cap reach every transfer on the instance.
let server: FreshServer;
let client: MarfaClient;
let operator: MarfaClient;
let book: string;
let counter = 0;

const name = (label: string): string => `${label}-${String((counter += 1))}`;
const items = (as: string) => ({ type: book, name: as, match_key: "ID" });
const BOOKS =
  "ID,Title,Author,Year\n1,Dune,Frank Herbert,1965\n2,Emma,Jane Austen,1815\n";

beforeAll(async () => {
  server = await bootFreshServer("transfers-edges");
  client = clientOf(server);
  operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  book = await bookType(client, "xfer-edge");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("who may use a transfer", () => {
  it("answers 404 to another credential that reads, confirms or cancels a transfer, and lets one that maintains the instance cancel it", async ({
    signal,
  }) => {
    const made = await start(client, {
      ...items(name("private")),
      content: BOOKS,
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);

    const other = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    expect((await other.getTransfer(made.id)).status).toBe(404);
    const confirmed = await other.confirmTransfer(made.id);
    expect(confirmed.status).toBe(404);
    expect((await client.getTransfer(made.id)).data.phase).toBe("previewed");

    const canceled = await operator.cancelTransfer(made.id);
    expect(canceled.status).toBe(200);
    expect((await client.getTransfer(made.id)).data.phase).toBe("canceled");
  });

  it("starts at once with a file the starting key uploaded and no item holds, and answers 404 blob_not_found to a key that neither uploaded it nor may read it", async ({
    signal,
  }) => {
    const hash = await upload(client, BOOKS);
    const own = await start(client, {
      ...items(name("uploaded")),
      blob: hash,
      format: "csv",
    });
    await settled(client, own.id, ["previewed"], signal);
    await client.cancelTransfer(own.id);

    const stranger = await client.createKey({
      label: "transfer-stranger",
      source: "transfer-stranger",
      permissions: [],
      type_permissions: { "*": "write" },
    });
    expect(stranger.ok, JSON.stringify(stranger.error)).toBe(true);
    const other = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: stranger.data.key,
    });
    const refused = await other.createTransfer({
      ...items(name("unread")),
      blob: hash,
      format: "csv",
    });
    expect(refused.status).toBe(404);
    expect(refused.error).toMatchObject({ error: { code: "blob_not_found" } });

    // The witness: once an item the stranger may read holds the file, the same start is taken.
    const lender = await client.createItem({
      type: "core.note",
      source: "import:core.note/lender",
      properties: { body: `![file](${hash})` },
    });
    expect(lender.ok, JSON.stringify(lender.error)).toBe(true);
    const read = await start(other, {
      ...items(name("read")),
      blob: hash,
      format: "csv",
    });
    await settled(other, read.id, ["previewed"], signal);
    await other.cancelTransfer(read.id);
  });

  it("lets the owner's session and the local control socket start a transfer, and only each of them read it", async ({
    signal,
  }) => {
    const sent = {
      import: { ...items(name("owner")), content: BOOKS, format: "csv" },
    };
    const owned = await fetch(`${server.apiUrl}/transfers`, {
      method: "POST",
      headers: {
        cookie: server.ownerCookie,
        origin: server.apiUrl,
        "content-type": "application/json",
      },
      body: JSON.stringify(sent),
    });
    expect(owned.status, await owned.clone().text()).toBe(202);
    const transfer = (await owned.json()) as { id: string };
    const seen = await fetch(`${server.apiUrl}/transfers/${transfer.id}`, {
      headers: { cookie: server.ownerCookie },
    });
    expect(seen.status).toBe(200);
    expect((await client.getTransfer(transfer.id)).status).toBe(404);
    // A session holds no permission on the data plane, so the API refuses what the transfer reads, and the transfer ends with that refusal.
    let ended:
      { phase: string; error?: { code: string; message: string } } | undefined;
    for (let tries = 0; tries < 100; tries += 1) {
      const polled = await fetch(`${server.apiUrl}/transfers/${transfer.id}`, {
        headers: { cookie: server.ownerCookie },
      });
      ended = (await polled.json()) as typeof ended;
      if (ended?.phase === "failed") break;
      await new Promise((again) => setTimeout(again, 50));
    }
    expect(ended?.phase).toBe("failed");
    expect(ended?.error?.code).toBe("transfer_failed");
    expect(ended?.error?.message).toContain("No access to type");

    const local = await controlRequest(server.controlSocket, "/transfers", {
      method: "POST",
      body: {
        import: {
          ...items(name("local")),
          content: BOOKS,
          format: "csv",
          confirm: true,
        },
      },
    });
    expect(local.status, JSON.stringify(local.body)).toBe(202);
    let done: Record<string, unknown> = local.body;
    for (let tries = 0; tries < 200 && done.phase !== "failed"; tries += 1) {
      await new Promise((again) => setTimeout(again, 50));
      done = (
        await controlRequest(
          server.controlSocket,
          `/transfers/${String(local.body.id)}`,
        )
      ).body;
    }
    // The local command holds no type map, so the data plane refuses what the transfer reads, as it refuses the command itself.
    expect(done.phase).toBe("failed");
    expect(done.error).toMatchObject({ code: "transfer_failed" });
    expect((await client.getTransfer(String(local.body.id))).status).toBe(404);
  });
});

describe("the file a transfer reads", () => {
  it("fails a workbook of several sheets with sheet_needed when none is named, and reads the sheet that is named", async ({
    signal,
  }) => {
    const file = workbook({
      Books: [
        ["ID", "Title", "Author", "Year"],
        [1, "Dune", "Frank Herbert", 1965],
      ],
      Notes: [["Remark"], ["not a book"]],
    });
    const blob = await upload(client, file, XLSX_MIME);
    const none = await start(client, {
      ...items(name("sheets")),
      blob,
      format: "xlsx",
    });
    const failed = await settled(client, none.id, ["failed"], signal);
    expect(failed.error?.code).toBe("sheet_needed");
    expect(failed.error?.message).toContain("Books");

    const named = await start(client, {
      ...items(name("sheet")),
      blob,
      format: "xlsx",
      sheet: "Books",
    });
    const previewed = await settled(client, named.id, ["previewed"], signal);
    expect(previewed.preview?.counts).toMatchObject({ new: 1 });
    await client.cancelTransfer(named.id);
  });

  it("fails a file of more than 100000 records with too_many_records and saves nothing", async ({
    signal,
  }) => {
    const as = name("many");
    const rows = ["ID,Title"];
    for (let at = 1; at <= 100_001; at += 1)
      rows.push(`${String(at)},T${String(at)}`);
    const made = await start(client, {
      ...items(as),
      blob: await upload(client, rows.join("\n")),
      format: "csv",
      confirm: true,
    });
    const failed = await settled(client, made.id, ["failed"], signal);
    expect(failed.error?.code).toBe("too_many_records");
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("the size of a file", () => {
  it("fails a file of more than 64 MiB with file_too_large and saves nothing", async ({
    signal,
  }) => {
    const as = name("huge");
    const line = "1,".padEnd(1023, "x") + "\n";
    const body = Buffer.from("ID,Title\n" + line.repeat(65 * 1024));
    expect(body.length).toBeGreaterThan(64 * 1024 * 1024);
    const made = await start(client, {
      ...items(as),
      blob: await upload(client, body),
      format: "csv",
      confirm: true,
    });
    const failed = await settled(client, made.id, ["failed"], signal);
    expect(failed.error?.code).toBe("file_too_large");
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("a transfer of items with links", () => {
  it("links each imported item to the item its cell names, and reports them", async ({
    signal,
  }) => {
    const target = await client.createItem({
      type: book,
      source: `import:${book}/link-targets`,
      properties: { title: "Dune Messiah" },
    });
    expect(target.ok, JSON.stringify(target.error)).toBe(true);
    const as = name("linked");
    const made = await start(client, {
      ...items(as),
      content: "ID,Title,Sequel\n1,Dune,Dune Messiah\n",
      format: "csv",
      links: [`Sequel=about:${book}`],
      confirm: true,
    });
    const ended = await settled(
      client,
      made.id,
      ["completed", "failed"],
      signal,
    );
    expect(ended.report).toMatchObject({ created: 1, complete: true });
    expect(ended.report?.undo.added_links).toHaveLength(1);
    const edges = await client.listEdges({ edge_type: "about" });
    expect(edges.data.data.map((edge) => edge.to_id)).toContain(
      target.data.item.id,
    );
  });
});

describe("the door of a transfer", () => {
  it("answers a replay of the same key with the same transfer and starts no second", async () => {
    const key = `transfer-${name("replay")}`;
    const input = {
      ...items(name("replayed")),
      content: BOOKS,
      format: "csv",
    };
    const first = await client.createTransfer(input, { idempotencyKey: key });
    expect(first.status).toBe(202);
    const again = await client.createTransfer(input, { idempotencyKey: key });
    expect(again.status).toBe(202);
    expect(again.data.id).toBe(first.data.id);
    await client.cancelTransfer(first.data.id);
  });

  it("answers 400 to a start that names no file, two files or no target", async () => {
    const none = await client.createTransfer({
      ...items(name("nofile")),
      format: "csv",
    });
    expect(none.status).toBe(400);
    const two = await client.createTransfer({
      ...items(name("twofiles")),
      content: BOOKS,
      blob: "sha256:" + "0".repeat(64),
      format: "csv",
    });
    expect(two.status).toBe(400);
    const nowhere = await client.createTransfer({
      content: BOOKS,
      format: "csv",
    });
    expect(nowhere.status).toBe(400);
  });

  it("reads inline content with no file stored and holds none", async ({
    signal,
  }) => {
    const made = await start(client, {
      ...items(name("inline")),
      content: BOOKS,
      format: "csv",
    });
    const previewed = await settled(client, made.id, ["previewed"], signal);
    expect(previewed.preview?.counts).toMatchObject({ new: 2 });
    await client.cancelTransfer(made.id);
  });
});

describe("the held runner", () => {
  it("keeps a transfer queued while the runner is held on another and reads it once the hold is cleared", async ({
    signal,
  }) => {
    await server.setFault(HOLD.claimed);
    const first = await start(client, {
      ...items(name("holding")),
      content: BOOKS,
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    expect((await client.getTransfer(first.id)).data.phase).toBe("reading");
    const behind = await start(client, {
      ...items(name("behind")),
      content: BOOKS,
      format: "csv",
    });
    expect((await client.getTransfer(behind.id)).data.phase).toBe("queued");
    await server.clearFault(HOLD.claimed);
    await settled(client, behind.id, ["previewed"], signal);
    await client.cancelTransfer(first.id);
    await client.cancelTransfer(behind.id);
  });
});
