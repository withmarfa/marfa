import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferStatus } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  type SheetCell,
  workbook,
  XLSX_MIME,
} from "../../utils/office-documents.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bookType,
  clientOf,
  endedExport,
  HOLD,
  itemsOf,
  settled,
  sourceOf,
  start,
  startExport,
  upload,
  writerOf,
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

  it("answers a key narrowed below the type its transfers hold without their preview or report, and with them once it reads the type again", async ({
    signal,
  }) => {
    const holder = await writerOf(server, client, "xfer-narrowed");
    const as = name("narrowed");
    const written = await start(holder.client, {
      ...items(as),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    await settled(holder.client, written.id, ["completed"], signal);
    const previewed = await start(holder.client, {
      ...items(as),
      content: BOOKS.replace("Dune", "Arrakis"),
      format: "csv",
    });
    await settled(holder.client, previewed.id, ["previewed"], signal);
    const exported = await startExport(holder.client, {
      type: book,
      format: "csv",
    });
    await endedExport(holder.client, exported.id, signal);

    // The witness: before the key is narrowed, each answer holds what Marfa holds.
    const before = await holder.client.getTransfer(previewed.id);
    expect(before.data.withheld).toBeUndefined();
    expect(
      before.data.preview?.records.flatMap((record) => record.changes ?? []),
    ).toContainEqual(expect.objectContaining({ in_marfa: "Dune" }));
    expect((await holder.client.getTransfer(written.id)).data.report).toEqual(
      expect.objectContaining({ created: 2 }),
    );
    expect((await holder.client.getExport(exported.id)).data.report?.type).toBe(
      book,
    );

    const narrowed = await client.updateKey(holder.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    for (const id of [previewed.id, written.id, exported.id]) {
      const read = await holder.client.getTransfer(id);
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      await expectMatchesSchema("GET", "/transfers/{id}", 200, read.data);
      expect(read.data.withheld).toBe(true);
      expect(read.data.preview).toBeUndefined();
      expect(read.data.report).toBeUndefined();
      expect(JSON.stringify(read.data)).not.toContain("Dune");
    }
    const canceled = await holder.client.cancelTransfer(previewed.id);
    expect(canceled.data).toMatchObject({ phase: "canceled", withheld: true });
    expect(canceled.data.report).toBeUndefined();

    const widened = await client.updateKey(holder.id, {
      type_permissions: { "*": "write" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    const again = await holder.client.getTransfer(previewed.id);
    expect(again.data.withheld).toBeUndefined();
    expect(again.data.report?.stopped).toBeTruthy();
  });

  it("answers a withheld transfer's error with its code only, and with its message once the key reads the type again", async ({
    signal,
  }) => {
    const holder = await writerOf(server, client, "xfer-withheld-error");
    const blob = await upload(
      holder.client,
      workbook({
        Books: [
          ["ID", "Title"],
          [1, "Dune"],
        ],
        Notes: [["Remark"]],
      }),
      XLSX_MIME,
    );
    const made = await start(holder.client, {
      ...items(name("withheld-error")),
      blob,
      format: "xlsx",
    });
    // The witness: while the key reads the type, the error carries its message.
    const failed = await settled(holder.client, made.id, ["failed"], signal);
    expect(failed.error?.code).toBe("sheet_needed");
    expect(failed.error?.message).toContain("Books");

    const narrowed = await client.updateKey(holder.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    const read = await holder.client.getTransfer(made.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema("GET", "/transfers/{id}", 200, read.data);
    expect(read.data.withheld).toBe(true);
    expect(read.data.error).toEqual({ code: "sheet_needed" });

    const widened = await client.updateKey(holder.id, {
      type_permissions: { "*": "write" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    const again = await holder.client.getTransfer(made.id);
    expect(again.data.withheld).toBeUndefined();
    expect(again.data.error?.message).toContain("Books");
  });

  it("answers a typeless export's error naming its types to a key that reads them, and withheld once the key is narrowed below one", async ({
    signal,
  }) => {
    const other = await bookType(client, `xfer-edge-other-${name("t")}`);
    for (const type of [book, other]) {
      const made = await client.createItem({
        type,
        properties: { title: "Dune" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
    }
    const view = await client.createView({
      title: "Two types",
      query: { types: [book, other] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const holder = await writerOf(server, client, "xfer-unnamed", "read");
    const made = await startExport(holder.client, {
      view: view.data.item.id,
      format: "csv",
    });
    const ended = await endedExport(holder.client, made.id, signal);
    expect(ended.phase).toBe("failed");

    // The witness: a key that reads every type, without grants.manage, reads the message naming the types.
    const whole = await holder.client.getExport(made.id);
    expect(whole.status, JSON.stringify(whole.error)).toBe(200);
    expect(whole.data.withheld).toBeUndefined();
    expect(whole.data.error?.code).toBe("invalid_export");
    expect(whole.data.error?.message).toContain(book);
    expect(whole.data.error?.message).toContain(other);

    const narrowed = await client.updateKey(holder.id, {
      type_permissions: { [book]: "read", "system.view": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    const withheld = await holder.client.getExport(made.id);
    expect(withheld.status, JSON.stringify(withheld.error)).toBe(200);
    await expectMatchesSchema("GET", "/transfers/{id}", 200, withheld.data);
    expect(withheld.data.withheld).toBe(true);
    expect(withheld.data.error).toEqual({ code: "invalid_export" });
    expect(JSON.stringify(withheld.data)).not.toContain(other);
  });

  it("answers an export of a view of one type withheld once its key may not read a type the view also lists", async ({
    signal,
  }) => {
    const other = await bookType(client, `xfer-edge-left-${name("t")}`);
    for (const type of [book, other]) {
      const made = await client.createItem({
        type,
        properties: { title: "Dune" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
    }
    const view = await client.createView({
      title: "Left out",
      query: { types: [book, other] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const holder = await writerOf(server, client, "xfer-left-out", "read");
    const made = await startExport(holder.client, {
      view: view.data.item.id,
      type: book,
      format: "csv",
    });
    const ended = await endedExport(holder.client, made.id, signal);
    expect(ended.phase).toBe("completed");

    // The witness: while the key reads both types, the report counts the type left out.
    const whole = await holder.client.getExport(made.id);
    expect(whole.data.withheld).toBeUndefined();
    expect(whole.data.report?.left_out).toEqual({ [other]: 1 });

    const narrowed = await client.updateKey(holder.id, {
      type_permissions: { [book]: "read", "system.view": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    const withheld = await holder.client.getExport(made.id);
    expect(withheld.status, JSON.stringify(withheld.error)).toBe(200);
    await expectMatchesSchema("GET", "/transfers/{id}", 200, withheld.data);
    expect(withheld.data.withheld).toBe(true);
    expect(withheld.data.report).toBeUndefined();
    expect(JSON.stringify(withheld.data)).not.toContain(other);
  });

  it("answers a maintainer's cancel of a transfer it did not start with its status only, also once it has ended", async ({
    signal,
  }) => {
    const made = await start(client, {
      ...items(name("maintained")),
      content: BOOKS,
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);
    // The witness: the transfer, read by the key that started it, holds the file's values and its target.
    const whole = JSON.stringify((await client.getTransfer(made.id)).data);
    for (const held of ["Dune", '"preview"', '"target"'])
      expect(whole).toContain(held);

    const status = [
      "created_at",
      "holder",
      "id",
      "kind",
      "phase",
      "progress",
      "updated_at",
      "yours",
    ];
    for (const time of ["open", "ended"]) {
      const canceled = await operator.cancelTransfer<TransferStatus>(made.id);
      expect(canceled.status, time).toBe(200);
      await expectMatchesSchema(
        "POST",
        "/transfers/{id}/cancel",
        200,
        canceled.data,
      );
      expect(Object.keys(canceled.data).sort(), time).toEqual(status);
      expect(canceled.data, time).toMatchObject({
        id: made.id,
        kind: "import",
        phase: "canceled",
        yours: false,
      });
    }
    // The witness for the ended transfer: its holder reads its report.
    const ended = await client.getTransfer(made.id);
    expect(ended.data.report?.stopped).toBeTruthy();

    // The witness: a failed transfer's message, read by its holder, quotes what the file named.
    const failing = await start(client, {
      ...items(name("maintained-failed")),
      content: "ID,Title,Sequel\n1,Dune,Dune Messiah\n",
      format: "csv",
      links: ["Sequel=about:user.nonesuch"],
      confirm: true,
    });
    const failed = await settled(client, failing.id, ["failed"], signal);
    expect(failed.error?.message).toContain("user.nonesuch");
    const seen = await operator.cancelTransfer<TransferStatus>(failing.id);
    expect(seen.status).toBe(200);
    await expectMatchesSchema("POST", "/transfers/{id}/cancel", 200, seen.data);
    expect(seen.data.error).toEqual({ code: "invalid_import" });
    expect(JSON.stringify(seen.data)).not.toContain("user.nonesuch");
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

  it("refuses a transfer to the owner's session and the local control socket as it refuses their item writes", async () => {
    const write = {
      items: [{ type: book, source: "import:session-write", properties: {} }],
    };
    const sent = {
      import: { ...items(name("owner")), content: BOOKS, format: "csv" },
    };
    const asSession = (path: string, body: unknown) =>
      fetch(`${server.apiUrl}${path}`, {
        method: "POST",
        headers: {
          cookie: server.ownerCookie,
          origin: server.apiUrl,
          "content-type": "application/json",
        },
        body: JSON.stringify(body),
      });

    // The witness: the item API itself answers each of them with this refusal.
    const itemWrite = await asSession("/items/bulk", write);
    expect(itemWrite.status).toBe(401);
    const refusal = (await itemWrite.json()) as {
      error: { code: string; message: string };
    };
    expect(refusal.error.code).toBe("unauthorized");

    const owned = await asSession("/transfers", sent);
    expect(owned.status).toBe(401);
    expect(await owned.json()).toEqual(refusal);

    const localWrite = await controlRequest(
      server.controlSocket,
      "/items/bulk",
      { method: "POST", body: write },
    );
    expect(localWrite.status).toBe(401);
    expect(localWrite.body).toEqual(refusal);
    const local = await controlRequest(server.controlSocket, "/transfers", {
      method: "POST",
      body: { import: { ...sent.import, confirm: true } },
    });
    expect(local.status).toBe(401);
    expect(local.body).toEqual(refusal);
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

  it("refuses each record that an array formula with no saved result covers, and reads the results of one that saved them", async ({
    signal,
  }) => {
    const read = async (years: { first?: number; second?: number }) => {
      const first: SheetCell = {
        formula: "D2:D3*1",
        array: "C2:C3",
        ...(years.first && { result: years.first }),
      };
      const file = workbook({
        Books: [
          ["ID", "Title", "Year"],
          [1, "Dune", first],
          [2, "Emma", ...(years.second ? [years.second] : [])],
          [3, "Ulysses", 1922],
        ],
      });
      const made = await start(client, {
        ...items(name("array")),
        blob: await upload(client, file, XLSX_MIME),
        format: "xlsx",
      });
      const previewed = await settled(client, made.id, ["previewed"], signal);
      await client.cancelTransfer(made.id);
      return previewed.preview!;
    };

    const saved = await read({ first: 1965, second: 1815 });
    expect(saved.counts).toMatchObject({ new: 3, refused: 0 });

    const unsaved = await read({});
    expect(unsaved.counts).toMatchObject({ new: 1, refused: 2 });
    const refused = unsaved.records.filter(
      (record) => record.outcome === "refused",
    );
    expect(refused.map((record) => record.position)).toEqual([
      "row 2",
      "row 3",
    ]);
    for (const record of refused) {
      const reasons = record.reasons?.join(" ");
      expect(reasons).toContain("Year");
      expect(reasons).toContain("never saved its result");
    }
  });

  it("names a formula with no saved result by its first 200 characters", async ({
    signal,
  }) => {
    const formula = `1${"+1".repeat(2000)}`;
    const file = workbook({
      Books: [
        ["ID", "Title", "Year"],
        [1, "Dune", { formula }],
      ],
    });
    const made = await start(client, {
      ...items(name("long-formula")),
      blob: await upload(client, file, XLSX_MIME),
      format: "xlsx",
    });
    const previewed = await settled(client, made.id, ["previewed"], signal);
    await client.cancelTransfer(made.id);
    const reasons = previewed.preview!.records[0]!.reasons!.join(" ");
    expect(reasons).toContain(formula.slice(0, 200));
    expect(reasons).not.toContain(formula.slice(0, 201));
  });

  it("fails a workbook whose array formulas cover more than 5000000 cells between them with too_many_cells and saves nothing", async ({
    signal,
  }) => {
    const as = name("arrays");
    // Each row starts an array formula over every row below it, so the cells covered grow with the square of the rows.
    const sheet = (rows: number): Buffer => {
      const last = `Z${String(rows + 1)}`;
      return workbook({
        Books: [
          ["ID", "Title", "Year"],
          ...Array.from({ length: rows }, (_, at): SheetCell[] => [
            at + 1,
            "Dune",
            { formula: "1", array: `C${String(at + 2)}:${last}` },
          ]),
        ],
      });
    };
    const few = await start(client, {
      ...items(name("arrays-few")),
      blob: await upload(client, sheet(10), XLSX_MIME),
      format: "xlsx",
    });
    await settled(client, few.id, ["previewed"], signal);
    await client.cancelTransfer(few.id);

    const many = await start(client, {
      ...items(as),
      blob: await upload(client, sheet(1000), XLSX_MIME),
      format: "xlsx",
      confirm: true,
    });
    const failed = await settled(client, many.id, ["failed"], signal);
    expect(failed.error?.code).toBe("too_many_cells");
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("fails a file that is not read within the time a read may take with read_too_long, saves nothing and reads the next", async ({
    signal,
  }) => {
    const as = name("slow");
    await server.setFault("fail:transfer:read-time=1");
    const slow = await start(client, {
      ...items(as),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    const failed = await settled(client, slow.id, ["failed"], signal);
    await server.clearFault("fail:transfer:read-time");
    expect(failed.error?.code).toBe("read_too_long");
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);

    const next = await start(client, {
      ...items(name("next")),
      content: BOOKS,
      format: "csv",
    });
    await settled(client, next.id, ["previewed"], signal);
    await client.cancelTransfer(next.id);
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
    expect(ended.report?.undo!.added_links).toHaveLength(1);
    const edges = await client.listEdges({ edge_type: "about" });
    expect(edges.data.data.map((edge) => edge.to_id)).toContain(
      target.data.item.id,
    );
  });
});

describe("a transfer whose link names a type nobody registered", () => {
  it("fails as invalid_import and names the type", async ({ signal }) => {
    const as = name("unlinked");
    const made = await start(client, {
      ...items(as),
      content: "ID,Title,Sequel\n1,Dune,Dune Messiah\n",
      format: "csv",
      links: ["Sequel=about:user.nonesuch"],
      confirm: true,
    });
    const failed = await settled(client, made.id, ["failed"], signal);
    expect(failed.error?.code).toBe("invalid_import");
    expect(failed.error?.message).toContain("user.nonesuch");
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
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

  it("answers 400 to a start that sends content with an encoding, and starts a transfer when the encoding is left out", async () => {
    const before = (await client.listTransfers()).data.data.length;
    const both = await client.createTransfer({
      ...items(name("encoded")),
      content: BOOKS,
      format: "csv",
      encoding: "windows-1252",
    });
    expect(both.status).toBe(400);
    expect(both.error).toMatchObject({ error: { code: "validation_error" } });
    expect(both.error?.error.message).toContain("content");
    expect(both.error?.error.message).toContain("encoding");
    const open = await client.listTransfers();
    expect(open.data.data).toHaveLength(before);
    // The witness: the same start with no encoding starts a transfer.
    const made = await start(client, {
      ...items(name("unencoded")),
      content: BOOKS,
      format: "csv",
    });
    await client.cancelTransfer(made.id);
  });

  it("answers 400 to an import whose format Marfa does not read, and starts a transfer when it names one", async () => {
    const before = (await client.listTransfers()).data.data.length;
    const pdf = await client.createTransfer({
      ...items(name("pdf")),
      content: BOOKS,
      format: "pdf",
    });
    expect(pdf.status).toBe(400);
    expect(pdf.error).toMatchObject({ error: { code: "validation_error" } });
    const open = await client.listTransfers();
    expect(open.data.data).toHaveLength(before);
    const made = await start(client, {
      ...items(name("csv")),
      content: BOOKS,
      format: "csv",
    });
    await client.cancelTransfer(made.id);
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
