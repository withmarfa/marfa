import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  BOOKS,
  bookType,
  clientOf,
  itemsOf,
  settled,
  sourceOf,
  start,
  upload,
} from "../../utils/transfers.js";

// A server of its own: a transfer is queued behind every other one on the instance.
let server: FreshServer;
let client: MarfaClient;
let book: string;
let counter = 0;

const name = (label: string): string => `${label}-${String((counter += 1))}`;

beforeAll(async () => {
  server = await bootFreshServer("transfers");
  client = clientOf(server);
  book = await bookType(client, "xfer-book");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const items = (as: string) => ({ type: book, name: as, match_key: "ID" });

describe("a transfer of a spreadsheet's items", () => {
  it("answers 202 with the transfer and previews an import without saving any item", async ({
    signal,
  }) => {
    const as = name("preview");
    const blob = await upload(client, BOOKS);
    const made = await client.createTransfer({
      ...items(as),
      blob,
      format: "csv",
    });
    expect(made.status).toBe(202);
    await expectMatchesSchema("POST", "/transfers", 202, made.data);
    expect(made.data.id).toMatch(/^[0-9a-f-]{36}$/);
    expect(["queued", "reading", "previewed"]).toContain(made.data.phase);

    const previewed = await settled(
      client,
      made.data.id,
      ["previewed"],
      signal,
    );
    expect(previewed.preview?.counts).toEqual({
      new: 2,
      changed: 0,
      unchanged: 0,
      refused: 0,
    });
    expect(previewed.preview?.records_total).toBe(2);
    expect(previewed.expires_at).toBeDefined();
    expect(previewed.report).toBeUndefined();
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("writes what the preview listed once confirmed, and reports it with what undoes it", async ({
    signal,
  }) => {
    const as = name("confirm");
    const blob = await upload(client, BOOKS);
    const made = await start(client, { ...items(as), blob, format: "csv" });
    await settled(client, made.id, ["previewed"], signal);

    const confirmed = await client.confirmTransfer(made.id);
    expect(confirmed.status).toBe(202);
    await expectMatchesSchema(
      "POST",
      "/transfers/{id}/confirm",
      202,
      confirmed.data,
    );
    const ended = await settled(client, made.id, ["completed"], signal);
    await expectMatchesSchema(
      "GET",
      "/transfers/{id}",
      200,
      (await client.getTransfer(made.id)).data,
    );
    expect(ended.report).toMatchObject({
      saved: true,
      complete: true,
      created: 2,
      updated: 0,
      unchanged: 0,
      stopped: null,
    });
    expect(ended.report?.undo!.created_items).toHaveLength(2);
    expect(ended.progress).toMatchObject({ records: 2, created: 2 });
    expect(ended.finished_at).toBeDefined();
    const saved = await itemsOf(client, book, sourceOf(book, as));
    expect(saved.map((item) => item.properties.title).sort()).toEqual([
      "Dune",
      "Emma",
    ]);
  });

  it("writes at once when the import says confirm and never waits at previewed", async ({
    signal,
  }) => {
    const as = name("straight");
    const made = await start(client, {
      ...items(as),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    expect(made.confirm).toBe(true);
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.report).toMatchObject({ created: 2, complete: true });
    expect(await itemsOf(client, book, sourceOf(book, as))).toHaveLength(2);
  });

  it("answers 409 transfer_not_previewed to a confirm of a transfer that is not previewed", async ({
    signal,
  }) => {
    const made = await start(client, {
      ...items(name("done")),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    await settled(client, made.id, ["completed"], signal);
    const refused = await client.confirmTransfer(made.id);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("transfer_not_previewed");
    expect(
      (refused.error?.error as { details?: { phase?: string } }).details?.phase,
    ).toBe("completed");
  });

  it("changes nothing and lists nothing to undo on a second run of rows with a match key", async ({
    signal,
  }) => {
    const as = name("twice");
    const run = async () => {
      const made = await start(client, {
        ...items(as),
        content: BOOKS,
        format: "csv",
        confirm: true,
      });
      return settled(client, made.id, ["completed"], signal);
    };
    const first = await run();
    expect(first.report).toMatchObject({ created: 2, updated: 0 });
    const second = await run();
    expect(second.preview?.counts).toEqual({
      new: 0,
      changed: 0,
      unchanged: 2,
      refused: 0,
    });
    expect(second.report).toMatchObject({ created: 0, updated: 0 });
    expect(second.report?.undo!.created_items).toEqual([]);
    expect(second.report?.undo!.changed_items).toEqual([]);
    expect(await itemsOf(client, book, sourceOf(book, as))).toHaveLength(2);
  });

  it("reports a record that changed after the preview and leaves it as it was", async ({
    signal,
  }) => {
    const as = name("meanwhile");
    const first = await start(client, {
      ...items(as),
      content: BOOKS,
      format: "csv",
      confirm: true,
    });
    await settled(client, first.id, ["completed"], signal);
    const [dune] = (await itemsOf(client, book, sourceOf(book, as))).filter(
      (item) => item.properties.title === "Dune",
    );

    const edit = await start(client, {
      ...items(as),
      content: "ID,Title\n1,Dune Messiah\n2,Emma\n",
      format: "csv",
    });
    const previewed = await settled(client, edit.id, ["previewed"], signal);
    expect(previewed.preview?.counts).toMatchObject({
      changed: 1,
      unchanged: 1,
    });

    const current = await client.getItem(dune!.id);
    const meanwhile = await client.updateItem(dune!.id, {
      version: current.data.item.version,
      properties: { title: "Dune, edited meanwhile" },
    });
    expect(meanwhile.ok, JSON.stringify(meanwhile.error)).toBe(true);

    expect((await client.confirmTransfer(edit.id)).status).toBe(202);
    const ended = await settled(client, edit.id, ["completed"], signal);
    expect(ended.report?.changed_since_preview).toHaveLength(1);
    expect(ended.report?.updated).toBe(0);
    const now = await client.getItem(dune!.id);
    expect(now.data.item.properties.title).toBe("Dune, edited meanwhile");
  });

  it("reads a Windows-1252 file and a UTF-8 file with a byte order mark with their text intact", async ({
    signal,
  }) => {
    const windows = await start(client, {
      ...items(name("cp1252")),
      blob: await upload(
        client,
        Buffer.from("ID,Title\n1,Caf\xe9 au lait\n", "latin1"),
      ),
      format: "csv",
      encoding: "windows-1252",
      confirm: true,
    });
    const first = await settled(client, windows.id, ["completed"], signal);
    const marked = await start(client, {
      ...items(name("bom")),
      blob: await upload(
        client,
        Buffer.concat([
          Buffer.from([0xef, 0xbb, 0xbf]),
          Buffer.from("ID,Title\n1,Café au lait\n"),
        ]),
      ),
      format: "csv",
      confirm: true,
    });
    const second = await settled(client, marked.id, ["completed"], signal);
    for (const ended of [first, second]) {
      expect(ended.report).toMatchObject({ created: 1, complete: true });
      const made = await client.getItem(ended.report!.undo!.created_items[0]!);
      expect(made.data.item.properties.title).toBe("Café au lait");
    }
  });

  it("keeps a value a blank cell holds unless the import clears blanks", async ({
    signal,
  }) => {
    const as = name("blanks");
    const seed = await start(client, {
      ...items(as),
      content: "ID,Title,Author\n1,Dune,Frank Herbert\n",
      format: "csv",
      confirm: true,
    });
    const made = await settled(client, seed.id, ["completed"], signal);
    const id = made.report!.undo!.created_items[0]!;
    const blank = "ID,Title,Author\n1,Dune,\n";

    const kept = await start(client, {
      ...items(as),
      content: blank,
      format: "csv",
      confirm: true,
    });
    await settled(client, kept.id, ["completed"], signal);
    expect((await client.getItem(id)).data.item.properties.author).toBe(
      "Frank Herbert",
    );

    const cleared = await start(client, {
      ...items(as),
      content: blank,
      format: "csv",
      blanks: "clear",
      confirm: true,
    });
    const ended = await settled(client, cleared.id, ["completed"], signal);
    expect(ended.report).toMatchObject({ updated: 1 });
    expect(
      (await client.getItem(id)).data.item.properties.author ?? null,
    ).toBeNull();
  });

  it("reads the cells a short row leaves out as blank, and refuses a row with more cells than the header names", async ({
    signal,
  }) => {
    const as = name("uneven-rows");
    const made = await start(client, {
      ...items(as),
      content:
        "ID,Title,Author\n1,Dune,Frank Herbert\n2,Emma\n3,Persuasion,Jane Austen,extra\n",
      format: "csv",
      confirm: true,
    });
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.report).toMatchObject({ created: 2, complete: false });
    expect(ended.report?.refused).toHaveLength(1);
    expect(ended.report?.refused?.[0]).toMatchObject({ position: "line 4" });
    const saved = await itemsOf(client, book, sourceOf(book, as));
    expect(saved.map((item) => item.properties.title).sort()).toEqual([
      "Dune",
      "Emma",
    ]);
    const emma = saved.find((item) => item.properties.title === "Emma");
    expect(emma?.properties.author ?? null).toBeNull();

    // The witness: a short row leaves a value the item holds as it is, as a blank cell does.
    const again = await start(client, {
      ...items(as),
      content: "ID,Title,Author\n1,Dune\n",
      format: "csv",
      confirm: true,
    });
    await settled(client, again.id, ["completed"], signal);
    const dune = (await itemsOf(client, book, sourceOf(book, as))).find(
      (item) => item.properties.title === "Dune",
    );
    expect(dune?.properties.author).toBe("Frank Herbert");
  });

  it("lists a record that cannot be written as refused and saves the rest", async ({
    signal,
  }) => {
    const as = name("refused");
    const made = await start(client, {
      ...items(as),
      content:
        "ID,Title,Year\n1,Dune,1965\n2,Emma,not a year\n3,Persuasion,1817\n",
      format: "csv",
      confirm: true,
    });
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.preview?.counts).toMatchObject({ new: 2, refused: 1 });
    expect(ended.report?.created).toBe(2);
    expect(ended.report?.refused).toHaveLength(1);
    expect(ended.report?.complete).toBe(false);
    expect(await itemsOf(client, book, sourceOf(book, as))).toHaveLength(2);
  });

  it("ends an import whose every record is refused as completed with the records listed as refused", async ({
    signal,
  }) => {
    const as = name("all-refused");
    const made = await start(client, {
      ...items(as),
      content: "ID,Title,Year\n1,Dune,soon\n2,Emma,not a year\n",
      format: "csv",
      confirm: true,
    });
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.error).toBeUndefined();
    expect(ended.report).toMatchObject({ created: 0, complete: false });
    expect(ended.report?.refused).toHaveLength(2);
    expect(await itemsOf(client, book, sourceOf(book, as))).toHaveLength(0);
  });
});

describe("a transfer of a spreadsheet's rows", () => {
  it("writes into a new table with the kinds named, and undoes the row batch the report lists", async ({
    signal,
  }) => {
    const made = await start(client, {
      new_table: "Wine list",
      content: "Name,Year\nRioja,2019\nChianti,2021\n",
      format: "csv",
      kinds: { Year: "integer" },
      confirm: true,
    });
    const ended = await settled(client, made.id, ["completed"], signal);
    expect(ended.preview?.new_table?.title).toBe("Wine list");
    expect(ended.report).toMatchObject({ created: 2, complete: true });
    expect(ended.report?.table).toEqual(expect.any(String));
    expect(ended.report?.undo!.row_batches).toHaveLength(1);

    const table = ended.report!.table!;
    const rows = await client.listRows(table, "table", { limit: 100 });
    expect(rows.data.data).toHaveLength(2);
    expect(typeof rows.data.data[0]!.values.year).toBe("number");

    const undone = await client.undoBatch(
      table,
      "table",
      ended.report!.undo!.row_batches[0]!,
    );
    expect(undone.status).toBe(200);
    const after = await client.listRows(table, "table", { limit: 100 });
    expect(after.data.data).toEqual([]);
  });
});
