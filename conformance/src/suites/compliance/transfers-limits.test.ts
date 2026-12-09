import { randomUUID } from "node:crypto";
import {
  afterAll,
  beforeAll,
  describe,
  expect,
  it,
  onTestFinished,
} from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferImport, TransferSummary } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bookType,
  clientOf,
  ENDED,
  itemsOf,
  settled,
  sourceOf,
  start,
  upload,
  writerOf,
} from "../../utils/transfers.js";

// A server of its own: the open-transfer limits count every transfer on the instance.
let server: FreshServer;
let client: MarfaClient;
let maintainer: MarfaClient;
let book: string;

const BOOKS = "ID,Title\n1,Dune\n2,Emma\n";
const items = (as: string, content = BOOKS): TransferImport => ({
  type: book,
  name: `${as}-${randomUUID()}`,
  match_key: "ID",
  content,
  format: "csv",
});

async function listed(as: MarfaClient): Promise<TransferSummary[]> {
  const res = await as.listTransfers();
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  await expectMatchesSchema("GET", "/transfers", 200, res.data);
  return res.data.data;
}

// Each test ends what it opened, so the limits it fills do not reach the next.
function closing(): string[] {
  const opened: string[] = [];
  onTestFinished(async () => {
    for (const id of opened) await maintainer.cancelTransfer(id);
  });
  return opened;
}

beforeAll(async () => {
  server = await bootFreshServer("transfers-limits");
  client = clientOf(server);
  maintainer = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  book = await bookType(client, "xfer-limits");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("a start the caller may not write", () => {
  it("refuses a start a read-only key may not write, for items, rows and a new table, and starts nothing", async ({
    signal,
  }) => {
    const opened = closing();
    const made = await start(client, {
      new_table: "Shelf",
      content: "Name\nDune\n",
      format: "csv",
      confirm: true,
    });
    const table = (await settled(client, made.id, ["completed"], signal))
      .report!.table!;
    const reader = await writerOf(server, client, "xfer-reader", "read");

    const starts: [string, TransferImport][] = [
      ["items", items("read-only")],
      [
        "rows",
        { item: table, table: "table", content: "Name\nEmma\n", format: "csv" },
      ],
      [
        "a new table",
        { new_table: "Mine", content: "Name\nx\n", format: "csv" },
      ],
    ];
    for (const [target, body] of starts) {
      const refused = await reader.client.createTransfer(body);
      expect(refused.status, target).toBe(403);
      expect(refused.error?.error.code, target).toBe("type_not_permitted");
    }
    expect(await listed(reader.client)).toEqual([]);

    // The witness: a key that writes is taken for each of the same starts.
    const writer = await writerOf(server, client, "xfer-writer-each");
    for (const [target, body] of starts) {
      const taken = await writer.client.createTransfer(body);
      expect(taken.status, `${target}: ${JSON.stringify(taken.error)}`).toBe(
        202,
      );
      opened.push(taken.data.id);
      await settled(
        writer.client,
        taken.data.id,
        [...ENDED, "previewed"],
        signal,
      );
      await writer.client.cancelTransfer(taken.data.id);
    }
  });

  it("answers a start sent again after its key lost write as it answers a new start", async ({
    signal,
  }) => {
    const opened = closing();
    const writer = await writerOf(server, client, "xfer-loses-write");
    const key = randomUUID();
    const body = items("replay");
    const first = await writer.client.createTransfer(body, {
      idempotencyKey: key,
    });
    expect(first.status).toBe(202);
    opened.push(first.data.id);
    await settled(writer.client, first.data.id, ["previewed"], signal);

    const narrowed = await client.updateKey(writer.id, {
      type_permissions: { "*": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    const replayed = await writer.client.createTransfer(body, {
      idempotencyKey: key,
    });
    expect(replayed.status).toBe(403);
    expect(replayed.error?.error.code).toBe("type_not_permitted");
    const fresh = await writer.client.createTransfer(items("replay-fresh"));
    expect(fresh.status).toBe(403);
    expect(fresh.error?.error.code).toBe("type_not_permitted");

    // The witness: with write given back, the same start answers the first transfer again.
    const widened = await client.updateKey(writer.id, {
      type_permissions: { "*": "write" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    const again = await writer.client.createTransfer(body, {
      idempotencyKey: key,
    });
    expect(again.status).toBe(202);
    expect(again.data.id).toBe(first.data.id);
  });
});

describe("an export the caller may not read", () => {
  async function shelf(): Promise<{ type: string; item: string }> {
    const type = `user.xfer-shelf-${randomUUID().slice(0, 8)}`;
    const registered = await client.registerType({
      id: type,
      fields: { title: { type: "string" } },
      tables: { rows: { columns: { name: { type: "string" } } } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const made = await client.createItem({
      type,
      properties: { title: "Shelf" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    return { type, item: made.data.item.id };
  }

  it("refuses an export of a type or a table the key may not read, and starts nothing", async ({
    signal,
  }) => {
    const opened = closing();
    const held = await shelf();
    const reader = await writerOf(server, client, "xfer-note-reader");
    const narrowed = await client.updateKey(reader.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);

    const typed = await reader.client.createExport({
      type: held.type,
      format: "csv",
    });
    expect(typed.status).toBe(403);
    expect(typed.error?.error.code).toBe("type_not_permitted");
    for (const item of [held.item, randomUUID()]) {
      const rows = await reader.client.createExport({
        item,
        table: "rows",
        format: "csv",
      });
      expect(rows.status, item).toBe(404);
      expect(rows.error?.error.code, item).toBe("item_not_found");
    }
    expect(await listed(reader.client)).toEqual([]);

    // The witness: a key that reads every type is taken for the same type and table.
    const wide = await writerOf(server, client, "xfer-every-reader", "read");
    for (const body of [
      { type: held.type, format: "csv" as const },
      { item: held.item, table: "rows", format: "csv" as const },
    ]) {
      const taken = await wide.client.createExport(body);
      expect(taken.status, JSON.stringify(taken.error)).toBe(202);
      opened.push(taken.data.id);
      await settled(wide.client, taken.data.id, ENDED, signal);
    }
  });

  it("refuses an export of a view the key may not read, or that does not exist, with 404 item_not_found and starts nothing", async ({
    signal,
  }) => {
    const opened = closing();
    const held = await shelf();
    const view = await client.createView({
      title: "Shelves",
      query: { types: [held.type] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const reader = await writerOf(server, client, "xfer-view-reader", "read");
    const narrowed = await client.updateKey(reader.id, {
      type_permissions: { [held.type]: "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);

    for (const body of [
      { view: view.data.item.id, format: "csv" as const },
      { view: view.data.item.id, type: held.type, format: "csv" as const },
      { view: randomUUID(), type: held.type, format: "csv" as const },
    ]) {
      const refused = await reader.client.createExport(body);
      expect(refused.status, JSON.stringify(body)).toBe(404);
      expect(refused.error?.error.code, JSON.stringify(body)).toBe(
        "item_not_found",
      );
    }
    expect(await listed(reader.client)).toEqual([]);

    const widened = await client.updateKey(reader.id, {
      type_permissions: { [held.type]: "read", "system.view": "read" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    // An item that is not a view, answered alike when the start is sent again.
    const notView = {
      view: held.item,
      type: held.type,
      format: "csv" as const,
    };
    const notViewKey = randomUUID();
    for (const options of [
      {},
      { idempotencyKey: notViewKey },
      { idempotencyKey: notViewKey },
    ]) {
      const refused = await reader.client.createExport(notView, options);
      expect(refused.status, JSON.stringify(options)).toBe(404);
      expect(refused.error?.error.code, JSON.stringify(options)).toBe(
        "item_not_found",
      );
    }
    expect(await listed(reader.client)).toEqual([]);

    // The witness: once the key reads the view, the same export is taken.
    const taken = await reader.client.createExport({
      view: view.data.item.id,
      type: held.type,
      format: "csv",
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(202);
    opened.push(taken.data.id);
    await settled(reader.client, taken.data.id, ENDED, signal);
  });

  it("answers an export's start sent again after its key lost read as it answers a new start", async ({
    signal,
  }) => {
    const opened = closing();
    const held = await shelf();
    const reader = await writerOf(server, client, "xfer-loses-read", "read");
    const view = await client.createView({
      title: "Shelves",
      query: { types: [held.type] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const bodies = [
      { type: held.type, format: "csv" as const },
      { item: held.item, table: "rows", format: "csv" as const },
      { view: view.data.item.id, type: held.type, format: "csv" as const },
    ];
    const keys = bodies.map(() => randomUUID());
    const first: string[] = [];
    for (const [at, body] of bodies.entries()) {
      const made = await reader.client.createExport(body, {
        idempotencyKey: keys[at],
      });
      expect(made.status, JSON.stringify(made.error)).toBe(202);
      opened.push(made.data.id);
      first.push(made.data.id);
      await settled(reader.client, made.data.id, ENDED, signal);
    }

    const narrowed = await client.updateKey(reader.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    const answers: [number, string][] = [
      [403, "type_not_permitted"],
      [404, "item_not_found"],
      [404, "item_not_found"],
    ];
    for (const [at, body] of bodies.entries()) {
      const [status, code] = answers[at]!;
      const replayed = await reader.client.createExport(body, {
        idempotencyKey: keys[at],
      });
      expect(replayed.status, code).toBe(status);
      expect(replayed.error?.error.code).toBe(code);
      const fresh = await reader.client.createExport(body);
      expect(fresh.status, code).toBe(status);
      expect(fresh.error?.error.code).toBe(code);
    }

    // The witness: with read given back, each start answers its first transfer again.
    const widened = await client.updateKey(reader.id, {
      type_permissions: { "*": "read" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    for (const [at, body] of bodies.entries()) {
      const again = await reader.client.createExport(body, {
        idempotencyKey: keys[at],
      });
      expect(again.status, JSON.stringify(again.error)).toBe(202);
      expect(again.data.id).toBe(first[at]);
    }
  });
});

describe("how many transfers one credential holds", () => {
  it("refuses a third open transfer of one key with 409 transfer_holder_limit_reached and admits another key's", async ({
    signal,
  }) => {
    const opened = closing();
    const one = await writerOf(server, client, "xfer-holder-one");
    const two = await writerOf(server, client, "xfer-holder-two");
    const three = await writerOf(server, client, "xfer-holder-three");
    const four = await writerOf(server, client, "xfer-holder-four");

    const first = await start(one.client, items("held"));
    opened.push(first.id);
    // Two starts race for the key's last place: one is taken, one refused.
    const raced = await Promise.all([
      one.client.createTransfer(items("raced")),
      one.client.createTransfer(items("raced")),
    ]);
    for (const answer of raced)
      if (answer.status === 202) opened.push(answer.data.id);
    expect(raced.map((answer) => answer.status).sort()).toEqual([202, 409]);
    const lost = raced.find((answer) => answer.status === 409)!;
    expect(lost.error?.error.code).toBe("transfer_holder_limit_reached");
    expect(lost.error?.error.details).toMatchObject({ limit: 2 });

    const third = await one.client.createTransfer(items("third"));
    expect(third.status).toBe(409);
    expect(third.error?.error.code).toBe("transfer_holder_limit_reached");
    expect(
      (await listed(one.client)).map((open) => open.id).sort(),
    ).toHaveLength(2);

    // Another key is admitted, and the instance's limit of four still holds.
    opened.push((await start(two.client, items("other"))).id);
    opened.push((await start(three.client, items("other"))).id);
    const fifth = await four.client.createTransfer(items("fifth"));
    expect(fifth.status).toBe(409);
    expect(fifth.error?.error.code).toBe("transfer_limit_reached");

    // The witness: once the first key ends one, it starts again.
    await settled(one.client, first.id, ["previewed"], signal);
    expect((await one.client.cancelTransfer(first.id)).data.phase).toBe(
      "canceled",
    );
    const after = await one.client.createTransfer(items("after"));
    expect(after.status, JSON.stringify(after.error)).toBe(202);
    opened.push(after.data.id);
  });
});

describe("the list of open transfers", () => {
  it("lists the open transfers a key started and no other key's, and none that has ended", async ({
    signal,
  }) => {
    const opened = closing();
    const one = await writerOf(server, client, "xfer-list-one");
    const two = await writerOf(server, client, "xfer-list-two");
    const own = await start(one.client, items("listed"));
    opened.push(own.id);
    const other = await start(two.client, items("listed"));
    opened.push(other.id);
    await settled(one.client, own.id, ["previewed"], signal);

    const seen = await listed(one.client);
    expect(seen.map((open) => open.id)).toEqual([own.id]);
    expect(seen[0]).toMatchObject({
      kind: "import",
      phase: "previewed",
      holder: "key",
      yours: true,
    });

    await one.client.cancelTransfer(own.id);
    expect(await listed(one.client)).toEqual([]);
    expect((await listed(two.client)).map((open) => open.id)).toEqual([
      other.id,
    ]);
  });

  it("lists every open transfer to a key that maintains the instance, as summaries only", async ({
    signal,
  }) => {
    const opened = closing();
    const one = await writerOf(server, client, "xfer-summary-one");
    const two = await writerOf(server, client, "xfer-summary-two");
    const first = await start(one.client, items("summary"));
    opened.push(first.id);
    const second = await start(two.client, items("summary"));
    opened.push(second.id);
    await settled(one.client, first.id, ["previewed"], signal);
    await settled(two.client, second.id, ["previewed"], signal);

    const all = await listed(maintainer);
    const ids = all.map((open) => open.id);
    expect(ids).toEqual(expect.arrayContaining([first.id, second.id]));
    for (const open of all.filter((each) =>
      [first.id, second.id].includes(each.id),
    )) {
      expect(Object.keys(open).sort()).toEqual([
        "created_at",
        "holder",
        "id",
        "kind",
        "phase",
        "updated_at",
        "yours",
      ]);
      expect(open.yours).toBe(false);
    }
    const text = JSON.stringify(all);
    const leaks = ["Dune", '"preview"', '"target"', "summary-"];
    // The witness: the transfer itself, read by the key that started it, holds each of them.
    const whole = JSON.stringify((await one.client.getTransfer(first.id)).data);
    for (const leaked of leaks) expect(whole).toContain(leaked);
    for (const leaked of [...leaks, '"report"'])
      expect(text).not.toContain(leaked);
  });
});

describe("the size of what a file holds", () => {
  it("fails a file of more than 16384 columns with too_many_columns and saves nothing", async ({
    signal,
  }) => {
    const opened = closing();
    const headers = Array.from({ length: 16_385 }, (_, at) => `c${String(at)}`);
    const body = { ...items("wide"), content: undefined };
    const made = await start(client, {
      ...body,
      blob: await upload(
        client,
        `ID,${headers.join(",")}\n1,${headers.map(() => "x").join(",")}\n`,
      ),
      confirm: true,
    });
    opened.push(made.id);
    const failed = await settled(client, made.id, ["failed"], signal);
    expect(failed.error?.code).toBe("too_many_columns");
    expect(await itemsOf(client, book, sourceOf(book, body.name!))).toEqual([]);
  });

  it("names how many records repeat a key and at most five of their places", async ({
    signal,
  }) => {
    const opened = closing();
    const lines = ["ID,Title"];
    for (let at = 1; at <= 8; at++) lines.push(`1,Book ${String(at)}`);
    const made = await start(client, items("repeats", lines.join("\n")));
    opened.push(made.id);
    const previewed = await settled(client, made.id, ["previewed"], signal);
    expect(previewed.preview?.counts.refused).toBe(8);
    const reasons = previewed.preview!.records.flatMap(
      (record) => record.reasons ?? [],
    );
    expect(reasons).toHaveLength(8);
    for (const reason of reasons) {
      expect(reason).toMatch(
        /^The key "1" appears in 8 records: [^,]+, [^,]+, [^,]+, [^,]+, [^,]+, and 3 more\./,
      );
    }
  });
});
