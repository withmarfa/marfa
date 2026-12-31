import { readFileSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferImport, TransferStatus } from "../../client/types.js";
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

async function trackType(): Promise<string> {
  const id = `user.${name("xfer-track")}`;
  const made = await client.registerType({
    id,
    fields: { title: { type: "string" }, track: { type: "object" } },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return id;
}

// Confirms a file that reads and finds its items, so that finding none of a file that fails means something.
async function readsThenFails(
  signal: AbortSignal,
  asked: {
    reads: { file: Buffer; saves: number };
    fails: Buffer[];
    code: string;
    format?: TransferImport["format"];
    more?: Partial<TransferImport>;
  },
): Promise<void> {
  const format = asked.format ?? "xlsx";
  const run = async (file: Buffer, phase: "completed" | "failed") => {
    const as = name("limit");
    const made = await start(client, {
      ...items(as),
      blob: await upload(
        client,
        file,
        format === "xlsx" ? XLSX_MIME : undefined,
      ),
      format,
      ...asked.more,
      confirm: true,
    });
    const ended = await settled(client, made.id, [phase], signal);
    return {
      code: ended.error?.code,
      saved: await itemsOf(client, book, sourceOf(book, as)),
    };
  };
  expect((await run(asked.reads.file, "completed")).saved).toHaveLength(
    asked.reads.saves,
  );
  for (const file of asked.fails)
    expect(await run(file, "failed")).toEqual({ code: asked.code, saved: [] });
}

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

  // XlsxWriter 3.2.9 wrote this workbook.
  const NUMBER_FORMATS = readFileSync(
    new URL("./fixtures/number-formats.xlsx", import.meta.url),
  );

  async function codeType(kind: "string" | "integer"): Promise<string> {
    const id = `user.${name("xfer-code")}`;
    const made = await client.registerType({
      id,
      fields: { code: { type: kind }, title: { type: "string" } },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    return id;
  }

  const formatted = async (sheet: string, more: Partial<TransferImport>) => ({
    blob: await upload(client, NUMBER_FORMATS, XLSX_MIME),
    format: "xlsx" as const,
    sheet,
    ...more,
  });

  it("matches and saves a number by the leading zeros its format shows", async ({
    signal,
  }) => {
    const type = await codeType("string");
    const import_ = async (more: Partial<TransferImport>) => {
      const made = await start(client, {
        type,
        match_key: "Code",
        map: { Code: "code" },
        confirm: true,
        ...more,
      });
      const { report } = await settled(client, made.id, ["completed"], signal);
      return report!;
    };
    const saved = async (as: string) =>
      (await itemsOf(client, type, sourceOf(type, as)))
        .map(({ source_id, properties }) => [
          source_id,
          properties["code"],
          properties["title"],
        ])
        .sort();

    const alone = name("codes");
    const workbook = await formatted("Codes", {});
    expect(await import_({ name: alone, ...workbook })).toMatchObject({
      created: 1,
    });
    expect(await saved(alone)).toEqual([["02134", "02134", "Fountain"]]);

    const beside = name("codes");
    const csv = "Code,Title\n02134,Old\n2134,Other\n";
    expect(
      await import_({ name: beside, content: csv, format: "csv" }),
    ).toMatchObject({ created: 2 });
    expect(await import_({ name: beside, ...workbook })).toMatchObject({
      created: 0,
      updated: 1,
    });
    expect(await saved(beside)).toEqual([
      ["02134", "02134", "Fountain"],
      ["2134", "2134", "Other"],
    ]);
  });

  it("previews and saves a number as a format of zeros and fixed characters shows it, and refuses one whose leading zeros it cannot show", async ({
    signal,
  }) => {
    const type = await codeType("string");
    const as = name("formats");
    const made = await start(client, {
      type,
      name: as,
      match_key: "Name",
      ...(await formatted("Formats", { map: { Name: "title" } })),
    });
    const { preview } = await settled(client, made.id, ["previewed"], signal);
    const refused = ["fraction", "grouped zeros", "optional"];
    expect(preview!.counts).toMatchObject({ new: 16, refused: refused.length });
    const reasons = preview!.records.flatMap((record) => record.reasons ?? []);
    expect(reasons).toHaveLength(refused.length);
    for (const reason of reasons) {
      expect(reason).toContain("Code");
      expect(reason).toContain("leading zeros");
    }

    await client.confirmTransfer(made.id);
    await settled(client, made.id, ["completed"], signal);
    const saved = await itemsOf(client, type, sourceOf(type, as));
    const codes = Object.fromEntries(
      saved.map(({ properties }) => [properties["title"], properties["code"]]),
    );
    expect(codes).toEqual({
      zeros: "02134",
      longer: "123456",
      negative: "-00042",
      zero: "000",
      dash: "02134-1234",
      dashes: "012-34-5678",
      quoted: "SKU-0042",
      escaped: "P-007",
      locale: "02134",
      formula: "02134",
      general: "2134",
      "one zero": "2134",
      decimals: "2.5",
      currency: "2134.5",
      percent: "0.05",
      grouped: "2134",
    });
    for (const { values } of preview!.samples) {
      const shown = values as { code: string; title: string };
      expect(shown.code).toBe(codes[shown.title]);
    }
    expect(preview!.samples.length).toBeGreaterThan(0);

    // Every saved value is the one a preview reads.
    const again = await start(client, {
      type,
      name: as,
      match_key: "Name",
      ...(await formatted("Formats", { map: { Name: "title" } })),
    });
    const second = await settled(client, again.id, ["previewed"], signal);
    await client.cancelTransfer(again.id);
    expect(second.preview!.counts).toEqual({
      new: 0,
      changed: 0,
      unchanged: 16,
      refused: refused.length,
    });
  });

  it("gives a number field the number whatever its format shows", async ({
    signal,
  }) => {
    const type = await codeType("integer");
    const as = name("numbers");
    const made = await start(client, {
      type,
      name: as,
      match_key: "Title",
      confirm: true,
      ...(await formatted("Codes", {})),
    });
    await settled(client, made.id, ["completed"], signal);
    const saved = await itemsOf(client, type, sourceOf(type, as));
    expect(saved.map(({ properties }) => properties["code"])).toEqual([2134]);
  });

  it("makes a new table's column text where a number's format shows leading zeros", async ({
    signal,
  }) => {
    const made = await start(client, {
      new_table: "Places",
      confirm: true,
      ...(await formatted("Table", {})),
    });
    const { report } = await settled(client, made.id, ["completed"], signal);
    const rows = await client.listRows(report!.table!, "table", { limit: 100 });
    expect(
      rows.data.data
        .map(({ values }) => [values["name"], values["zip"], values["whole"]])
        .sort(),
    ).toEqual([
      ["a", "02134", 94110],
      ["b", "94110", 10001],
      ["c", "501", 60601],
    ]);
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

  it("refuses the records an array formula covers past a first cell that alone has a result, and leaves a blank that the file leaves out beside other results", async ({
    signal,
  }) => {
    const read = async (last: SheetCell[]) => {
      const first = { formula: "D2:D4*1", array: "C2:C4", result: 0 };
      const file = workbook({
        Books: [
          ["ID", "Title", "Year"],
          [1, "Dune", first],
          [2, "Emma"],
          [3, "Ulysses", ...last],
        ],
      });
      const made = await start(client, {
        ...items(name("array-first")),
        blob: await upload(client, file, XLSX_MIME),
        format: "xlsx",
      });
      const previewed = await settled(client, made.id, ["previewed"], signal);
      await client.cancelTransfer(made.id);
      return previewed.preview!;
    };

    expect((await read([1922])).counts).toMatchObject({ new: 3, refused: 0 });

    const alone = await read([]);
    expect(alone.counts).toMatchObject({ new: 1, refused: 2 });
    for (const record of alone.records.slice(1)) {
      expect(record.outcome).toBe("refused");
      expect(record.reasons?.join(" ")).toContain("never saved its result");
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
    // Each row starts an array formula over every row below it, so the cells covered grow with the square of the rows.
    const sheet = (rows: number, result?: number): Buffer => {
      const last = `Z${String(rows + 1)}`;
      return workbook({
        Books: [
          ["ID", "Title", "Year"],
          ...Array.from({ length: rows }, (_, at): SheetCell[] => [
            at + 1,
            "Dune",
            {
              formula: "1",
              array: `C${String(at + 2)}:${last}`,
              ...(result !== undefined && { result }),
            },
          ]),
        ],
      });
    };
    const saved = workbook({
      Books: [
        ["ID", "Title", "Year"],
        [1, "Dune", { formula: "1", array: "C2:C3", result: 1965 }],
        [2, "Emma", 1815],
      ],
    });
    await readsThenFails(signal, {
      reads: { file: saved, saves: 2 },
      fails: [sheet(1000), sheet(1000, 1965)],
      code: "too_many_cells",
    });
  });

  it("fails a workbook that would take too much memory to open with workbook_too_big and saves nothing", async ({
    signal,
  }) => {
    const styled = (styles: number): Buffer =>
      workbook(
        {
          Books: [
            ["ID", "Title"],
            [1, "Dune"],
          ],
        },
        {
          "xl/styles.xml": `<styleSheet><cellXfs>${"<xf/>".repeat(styles)}</cellXfs></styleSheet>`,
        },
      );
    await readsThenFails(signal, {
      reads: { file: styled(1000), saves: 1 },
      fails: [styled(1_100_000)],
      code: "workbook_too_big",
    });
  });

  it("reads a workbook with a tag or a cell of 2097152 bytes, and fails one with a byte more with workbook_too_big and saves nothing", async ({
    signal,
  }) => {
    const limit = 2_097_152;
    const celled = (bytes: number): Buffer =>
      workbook({
        Books: [
          ["ID", "Title", "Long"],
          [1, "Dune", "x".repeat(bytes)],
        ],
      });
    const tagged = (bytes: number): Buffer => {
      const open = '<row x="';
      const row = `${open}${"x".repeat(bytes - open.length - 2)}">`;
      const cells = ["ID", "Title", "Long"].map(
        (header) => `<c t="inlineStr"><is><t>${header}</t></is></c>`,
      );
      return workbook(
        { Books: [] },
        {
          "xl/worksheets/sheet1.xml": `<worksheet><sheetData><row>${cells.join("")}</row>${row}<c><v>1</v></c></row></sheetData></worksheet>`,
        },
      );
    };
    for (const file of [celled, tagged])
      await readsThenFails(signal, {
        reads: { file: file(limit), saves: 1 },
        fails: [file(limit + 1)],
        code: "workbook_too_big",
        more: { skip: ["Long"] },
      });
  });

  it("counts the comments inside the text of a cell or a name of a workbook with the text", async ({
    signal,
  }) => {
    const comments = (bytes: number) => "<!---->".repeat(Math.ceil(bytes / 7));
    const commented = (at: "cell" | "name", bytes: number): Buffer => {
      const title = at === "cell" ? `Dune${comments(bytes)}` : "Dune";
      const name = at === "name" ? `A1${comments(bytes)}` : "A1";
      return workbook(
        {
          Books: [
            ["ID", "Title"],
            [1, title],
          ],
        },
        {
          "xl/workbook.xml": `<workbook><sheets><sheet name="Books" id="rId1"/></sheets><definedNames><definedName name="n">${name}</definedName></definedNames></workbook>`,
        },
      );
    };
    for (const at of ["cell", "name"] as const)
      await readsThenFails(signal, {
        reads: { file: commented(at, 1000), saves: 1 },
        fails: [commented(at, 2_097_152)],
        code: "workbook_too_big",
      });
  });

  it("fails a file whose cells hold more than 5000000 values in their JSON lists with too_many_cells and saves nothing", async ({
    signal,
  }) => {
    const listed = (values: number): Buffer => {
      const list = `[${Array.from({ length: values }, () => '""a""').join(",")}]`;
      const rows = [1, 2, 3, 4, 5].map((id) => `${String(id)},T,"${list}"`);
      return Buffer.from(`ID,Title,Tags\n${rows.join("\n")}\n`);
    };
    await readsThenFails(signal, {
      reads: { file: listed(1), saves: 5 },
      fails: [listed(1_000_000)],
      code: "too_many_cells",
      format: "csv",
    });
  });

  it("fails a JSON or JSON Lines file of more than 5000000 values with too_many_cells and saves nothing", async ({
    signal,
  }) => {
    // A record of a file that reads holds two values, and no list of a record holds more than a type allows.
    const zeros = (values: number) => "0,".repeat(values - 1) + "0";
    const list = `[${zeros(10_000)}]`;
    const file = (records: number): string[] =>
      Array.from(
        { length: records },
        (_, at) => `{"ID":${String(at)},"Title":"T","Long":${list}}`,
      );
    for (const format of ["json", "jsonl"] as const) {
      const written = (records: number): Buffer => {
        const lines = file(records);
        return Buffer.from(
          format === "json" ? `[${lines.join(",")}]` : lines.join("\n"),
        );
      };
      await readsThenFails(signal, {
        reads: { file: written(2), saves: 2 },
        fails: [written(500)],
        code: "too_many_cells",
        format,
        more: { skip: ["Long"] },
      });
    }

    // An empty list or object is one value, so this file holds half of what its brackets and commas come to.
    const empty = `[${"[],{},".repeat(4_999)}[],{}]`;
    const as = name("empty-lists");
    const made = await start(client, {
      ...items(as),
      blob: await upload(
        client,
        `[${Array.from(
          { length: 300 },
          (_, at) => `{"ID":${String(at)},"Title":"T","Long":${empty}}`,
        ).join(",")}]`,
      ),
      format: "json",
      skip: ["Long"],
      confirm: true,
    });
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.report).toMatchObject({ created: 300, complete: true });
  });

  it("saves a record of 1000000 values, and refuses one of a value more alone, from a cell and from a JSON file", async ({
    signal,
  }) => {
    const type = await trackType();
    // The object, its list and the title are three of the record's values.
    const record = (values: number) => ({
      track: { points: Array.from({ length: values - 3 }, () => 0) },
    });
    const quoted = (value: unknown) =>
      `"${JSON.stringify(value).replaceAll('"', '""')}"`;
    const records = [record(1_000_000), record(1_000_001), { track: {} }];
    for (const [format, content] of [
      [
        "csv",
        `ID,Title,Track\n${records.map(({ track }, at) => `${String(at)},T,${quoted(track)}`).join("\n")}\n`,
      ],
      [
        "json",
        JSON.stringify(
          records.map(({ track }, at) => ({
            ID: String(at),
            Title: "T",
            Track: track,
          })),
        ),
      ],
    ] as const) {
      const as = name("wide-record");
      const made = await start(client, {
        type,
        name: as,
        match_key: "ID",
        blob: await upload(client, content),
        format,
        confirm: true,
      });
      const ended = await settled(client, made.id, ["completed"], signal);
      expect(ended.report, format).toMatchObject({ created: 2 });
      expect(ended.report!.refused, format).toHaveLength(1);
      expect(ended.report!.refused![0]!.reasons, format).toEqual([
        expect.stringContaining("at most 1000000 values"),
      ]);
      const saved = await itemsOf(client, type, sourceOf(type, as));
      expect(saved.map((item) => item.source_id).sort()).toEqual(["0", "2"]);
      const [largest] = saved.filter((item) => item.source_id === "0");
      expect(largest!.properties.track).toEqual(records[0]!.track);
    }
  });

  it("refuses both records of a key that one of them holds beside too many values or a value too large, and leaves what Marfa holds", async ({
    signal,
  }) => {
    const type = await trackType();
    const as = name("kept-key");
    const table = await client.createItem({
      type: "core.table",
      properties: {
        title: "Wines",
        columns: { name: { type: "string" }, note: { type: "string" } },
      },
    });
    expect(table.ok, JSON.stringify(table.error)).toBe(true);
    const rows = {
      item: table.data.item.id,
      table: "table",
      match_key: "name",
    };
    const books = { type, name: as, match_key: "ID" };
    const run = async (target: Partial<TransferImport>, records: unknown[]) => {
      const made = await start(client, {
        ...target,
        blob: await upload(client, JSON.stringify(records)),
        format: "json",
        confirm: true,
      });
      return (await settled(client, made.id, ["completed"], signal)).report!;
    };
    const many = { points: Array.from({ length: 1_000_001 }, () => 0) };
    for (const [target, first, second] of [
      [
        rows,
        { note: "n".repeat(70_000), name: "Rioja" },
        { note: "second", name: "Rioja" },
      ],
      [
        books,
        { Track: many, Title: "first", ID: "1" },
        { Title: "second", ID: "1" },
      ],
    ] as const) {
      const held = { ...second, [target === rows ? "note" : "Title"]: "held" };
      expect(await run(target, [held])).toMatchObject({ created: 1 });
      expect(
        await run(target, [
          { ...second, [target === rows ? "name" : "ID"]: "other" },
        ]),
      ).toMatchObject({ created: 1 });
      const report = await run(target, [first, second]);
      expect(report).toMatchObject({
        created: 0,
        updated: 0,
        totals: { refused: 2 },
      });
      for (const refused of report.refused!)
        expect(refused.reasons.at(-1)).toContain("appears in 2 records");
    }
    const read = await client.listRows(rows.item, rows.table);
    expect(read.data.data.map((row) => row.values.note).sort()).toEqual([
      "held",
      "second",
    ]);
    const saved = await itemsOf(client, type, sourceOf(type, as));
    expect(saved.map((item) => item.properties.title).sort()).toEqual([
      "held",
      "second",
    ]);
  });

  it("refuses only the record of an item too large to compare, names its key, and imports past one that no record names", async ({
    signal,
  }) => {
    const type = await trackType();
    const as = name("large-held");
    const points = Array.from({ length: 2_000_001 }, () => 0);
    for (const [key, properties] of [
      ["unnamed", { title: "Old", track: { points } }],
      ["small", { title: "Old" }],
      ["large", { title: "Old", track: { points } }],
      ["last", { title: "Old" }],
    ] as const) {
      const made = await client.bulkItems({
        items: [
          { type, source: sourceOf(type, as), source_id: key, properties },
        ],
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
    }
    const titles = async () =>
      Object.fromEntries(
        (await itemsOf(client, type, sourceOf(type, as))).map((item) => [
          item.source_id,
          item.properties.title,
        ]),
      );
    const run = async (keys: string[]) => {
      const made = await start(client, {
        type,
        name: as,
        match_key: "ID",
        content: `ID,Title\n${keys.map((key) => `${key},New`).join("\n")}\n`,
        format: "csv",
        confirm: true,
      });
      return (await settled(client, made.id, ["completed"], signal)).report!;
    };
    expect(await run(["small"])).toMatchObject({ updated: 1, complete: true });
    const report = await run(["small", "large", "last", "added"]);
    expect(report).toMatchObject({
      created: 1,
      updated: 1,
      unchanged: 1,
      totals: { refused: 1 },
    });
    expect(report.refused![0]!.reasons).toEqual([
      expect.stringMatching(/"large" is too large to compare/),
    ]);
    expect(await titles()).toEqual({
      unnamed: "Old",
      small: "New",
      large: "Old",
      last: "New",
      added: "New",
    });
  });

  it("fails an import that would hold more than 2147483648 bytes in memory with too_much_text and saves nothing", async ({
    signal,
  }) => {
    // Every record of this file takes room for each of its links, and no record of the file that reads does.
    const links: string[] = [];
    for (let at = 0; at < 24; at += 1) {
      const id = `xfer-held-${String(at)}`;
      const made = await client.registerEdgeType({
        id,
        cardinality: "many-to-many",
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      links.push(`Linked=${id}:${book}`);
    }
    const file = (records: number, linked: string): Buffer =>
      Buffer.from(
        `ID,Title,Linked\n${Array.from(
          { length: records },
          (_, at) => `${String(at)},T,${linked}`,
        ).join("\n")}\n`,
      );
    await readsThenFails(signal, {
      reads: { file: file(3, ""), saves: 3 },
      fails: [file(100_000, "T")],
      code: "too_much_text",
      format: "csv",
      more: { links },
    });
  });

  it("cuts the message of an error to 4000 characters, and counts the columns it has no room to name", async ({
    signal,
  }) => {
    const failing = async (headers: string[], zone?: string) => {
      const made = await start(client, {
        ...items(name("message")),
        content: `ID,Title,${headers.join(",")}\n1,Dune\n`,
        format: "csv",
        time_zone: zone,
      });
      const failed = await settled(client, made.id, ["failed"], signal);
      return failed.error!.message!;
    };
    const one = await failing(["Region"]);
    expect(one).toContain('"Region"');
    expect(one).not.toContain("more");

    const headers = Array.from(
      { length: 200 },
      (_, at) => `${"h".repeat(150)}${String(at)}`,
    );
    const many = await failing(headers);
    expect(many.length).toBeLessThanOrEqual(4000);
    expect(many).toContain(`"${headers[0]!}"`);
    const named = headers.filter((header) => many.includes(`"${header}"`));
    expect(many).toContain(`and ${String(200 - named.length)} more`);

    const long = await failing(["Year"], "z".repeat(10_000));
    expect(long).toHaveLength(4001);
    expect(long.endsWith("…")).toBe(true);
  });

  it("shows a long header cut in the preview, and maps, skips and matches a column by the header as it is shown", async ({
    signal,
  }) => {
    const [id, title, other] = ["i", "t", "o"].map((letter) =>
      letter.repeat(5000),
    ) as [string, string, string];
    const content = `${id},${title},${other}\n1,Dune,x\n`;
    const shown = (header: string) => `${header.slice(0, 200)}…`;
    for (const named of [(header: string) => header, shown]) {
      const made = await start(client, {
        ...items(name("long-header")),
        match_key: named(id),
        map: { [named(title)]: "title" },
        skip: [named(other)],
        content,
        format: "csv",
      });
      const previewed = await settled(client, made.id, ["previewed"], signal);
      await client.cancelTransfer(made.id);
      expect(previewed.preview!.columns).toEqual([
        { header: shown(id), to: null },
        { header: shown(title), to: "title" },
        { header: shown(other), to: null },
      ]);
      expect(previewed.preview!.records[0]).toMatchObject({
        key: "1",
        outcome: "new",
      });
    }
  });

  it("shows a long key and long values cut in the preview and the report, and saves and matches them whole", async ({
    signal,
  }) => {
    const type = "user.xfer-long";
    const registered = await client.registerType({
      id: type,
      fields: { title: { type: "string" }, parts: { type: "object" } },
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const shown = (text: string) => `${text.slice(0, 200)}…`;
    const [key, other] = ["k", "o"].map((letter) => letter.repeat(1000)) as [
      string,
      string,
    ];
    const record = (id: string, letter: string) => ({
      ID: id,
      title: letter.repeat(1000),
      parts: { all: Array.from({ length: 300 }, () => letter) },
      tags: Array.from(
        { length: 50 },
        (_, at) => `${letter} ${String(at).padStart(2, "0")}`,
      ),
    });
    const as = name("long");
    const asked = (letter: string) => ({
      type,
      name: as,
      match_key: "ID",
      content: JSON.stringify([record(key, letter), record(other, letter)]),
      format: "json" as const,
    });
    const values = (letter: string) => ({
      title: shown(record(key, letter).title),
      parts: shown(JSON.stringify(record(key, letter).parts)),
    });

    const first = await start(client, asked("a"));
    const added = await settled(client, first.id, ["previewed"], signal);
    expect(added.preview!.samples[0]).toMatchObject({
      key: shown(key),
      values: values("a"),
    });
    expect(added.preview!.records[0]!.key).toBe(shown(key));
    await client.confirmTransfer(first.id);
    await settled(client, first.id, ["completed"], signal);
    const saved = await itemsOf(client, type, sourceOf(type, as));
    const held = saved.find((item) => item.source_id === key)!;
    const { title, parts } = record(key, "a");
    expect(held.properties).toEqual({ title, parts });

    const second = await start(client, asked("b"));
    const changed = await settled(client, second.id, ["previewed"], signal);
    expect(changed.preview!.counts).toMatchObject({ new: 0, changed: 2 });
    const tags = (letter: string) =>
      shown(JSON.stringify(record(key, letter).tags));
    const fields = [
      ...(["title", "parts"] as const).map((field) => ({
        field,
        in_marfa: values("a")[field],
        from_file: values("b")[field],
      })),
      { field: "tags", in_marfa: tags("a"), from_file: tags("b") },
    ];
    expect(changed.preview!.records[0]).toMatchObject({
      key: shown(key),
      changes: fields,
    });
    const edited = await client.updateItem(held.id, {
      version: 1,
      properties: { title: "Edited" },
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    await client.confirmTransfer(second.id);
    const ended = await settled(client, second.id, ["completed"], signal);
    expect(ended.report!.updated).toBe(1);
    expect(
      ended.report!.changed_since_preview!.map((mark) => mark.key),
    ).toEqual([shown(key)]);
    const after = await itemsOf(client, type, sourceOf(type, as));
    expect(
      after.find((item) => item.source_id === other)!.properties.title,
    ).toBe("b".repeat(1000));
  });

  it("ends the lists of a preview and a report where they come to 8388608 bytes, and still counts every record", async ({
    signal,
  }) => {
    const limit = 8_388_608;
    // One text that every cell shares, of characters that each take six bytes in JSON.
    const text = "_x0001_".repeat(199);
    const file = (headers: string[], rows: (at: number) => string[]) => {
      const cells = (of: string[]) => `<row>${of.join("")}</row>`;
      const header = headers.map((name) => `<c t="str"><v>${name}</v></c>`);
      const body = Array.from({ length: 200 }, (_, at) => cells(rows(at)));
      return workbook(
        { Books: [] },
        {
          "xl/sharedStrings.xml": `<sst><si><t>${text}</t></si></sst>`,
          "xl/worksheets/sheet1.xml": `<worksheet><sheetData>${cells(header)}${body.join("")}</sheetData></worksheet>`,
        },
      );
    };
    const long = '<c t="s"><v>0</v></c>';
    const size = (entries: unknown) =>
      Buffer.byteLength(JSON.stringify(entries));

    // No cell is a number, so each record is refused with a reason for each column.
    const headers = Array.from({ length: 64 }, (_, at) => `n${String(at)}`);
    const refused = await start(client, {
      new_table: "Numbers",
      kinds: Object.fromEntries(headers.map((header) => [header, "number"])),
      blob: await upload(
        client,
        file(headers, () => headers.map(() => long)),
        XLSX_MIME,
      ),
      format: "xlsx",
    });
    const { preview } = await settled(
      client,
      refused.id,
      ["previewed"],
      signal,
    );
    const entry = size(preview!.records[0]);
    expect(preview).toMatchObject({
      counts: { refused: 200 },
      records_total: 200,
      records_listed: false,
    });
    expect(size(preview!.records)).toBeLessThan(limit + 200);
    expect(size(preview!.records)).toBeGreaterThan(limit - 2 * entry);
    await client.confirmTransfer(refused.id);
    const { report } = await settled(client, refused.id, ["completed"], signal);
    expect(report!.totals!.refused).toBe(200);
    expect(size(report!.refused)).toBeLessThan(limit + 200);
    expect(size(report!.refused)).toBeGreaterThan(limit - 2 * entry);

    // Each sample holds a text for each of its fields.
    const fields = Array.from({ length: 1600 }, (_, at) => `f${String(at)}`);
    const type = "user.xfer-wide";
    const registered = await client.registerType({
      id: type,
      fields: Object.fromEntries(
        fields.map((field) => [field, { type: "string" as const }]),
      ),
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const sampled = await start(client, {
      type,
      name: name("wide"),
      match_key: "ID",
      blob: await upload(
        client,
        file(["ID", ...fields], (at) => [
          `<c><v>${String(at)}</v></c>`,
          ...fields.map(() => long),
        ]),
        XLSX_MIME,
      ),
      format: "xlsx",
    });
    const wide = await settled(client, sampled.id, ["previewed"], signal);
    await client.cancelTransfer(sampled.id);
    expect(wide.preview!.counts.new).toBe(200);
    expect(wide.preview!.samples).toHaveLength(4);
    expect(size(wide.preview!.samples)).toBeLessThan(limit);
  });

  it("quotes the first 200 characters of a long value in a record's reasons", async ({
    signal,
  }) => {
    const year = "nineteen".repeat(1000);
    const made = await start(client, {
      ...items(name("long-value")),
      content: `ID,Title,Year\n1,Dune,${year}\n`,
      format: "csv",
    });
    const previewed = await settled(client, made.id, ["previewed"], signal);
    await client.cancelTransfer(made.id);
    const reasons = previewed.preview!.records[0]!.reasons!.join(" ");
    expect(reasons).toContain(`${year.slice(0, 200)}…`);
    expect(reasons).not.toContain(year.slice(0, 201));
  });

  it("fails a file that is not read within the time a read may take with read_too_long, saves nothing and reads the next", async ({
    signal,
  }) => {
    const written = name("in-time");
    const reads = await start(client, {
      ...items(written),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    await settled(client, reads.id, ["completed"], signal);
    expect(await itemsOf(client, book, sourceOf(book, written))).toHaveLength(
      2,
    );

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

  it("fails a file that its store does not send in time with read_too_long", async ({
    signal,
  }) => {
    const blob = await upload(client, BOOKS);
    await server.setFault("hold:blob-read");
    await server.setFault("fail:transfer:read-time=1");
    const made = await start(client, {
      ...items(name("unsent")),
      blob,
      format: "csv",
    });
    const failed = await settled(client, made.id, ["failed"], signal);
    await server.clearFault("hold:blob-read");
    await server.clearFault("fail:transfer:read-time");
    expect(failed.error?.code).toBe("read_too_long");
  });

  it("ends a transfer canceled while its store has not sent the file, and runs the next", async ({
    signal,
  }) => {
    const blob = await upload(client, BOOKS);
    await server.setFault("hold:blob-read");
    const made = await start(client, {
      ...items(name("held-file")),
      blob,
      format: "csv",
    });
    await server.waitForHold("hold:blob-read", signal);
    const canceled = await client.cancelTransfer(made.id);
    expect(canceled.data.phase).toBe("canceled");

    // The store still holds the first file back, so the next runs only if nothing waits for it.
    const next = await start(client, {
      ...items(name("after-held")),
      content: BOOKS,
      format: "csv",
    });
    await settled(client, next.id, ["previewed"], signal);
    await server.clearFault("hold:blob-read");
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
