import { createHash } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferExport } from "../../client/types.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  connectorKey,
  installed,
  local,
  mint,
  onTickets,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  clientOf,
  endedExport,
  exported,
  settled,
  start,
  startExport,
  upload,
} from "../../utils/transfers.js";

// A server of its own: a type holds only the items the file's fixtures put in it, so each count is exact.
let server: FreshServer;
let client: MarfaClient;
let counter = 0;

const label = (as: string): string => `${as}-${String((counter += 1))}`;
const FORMATS = ["csv", "tsv", "json", "jsonl"] as const;

const FIELDS = {
  title: { type: "string" as const },
  author: { type: "string" as const },
  year: { type: "integer" as const },
};

async function typeOf(
  as: string,
  extra: Record<string, unknown> = {},
): Promise<string> {
  const id = `user.${label(as)}`;
  const made = await client.registerType({
    id,
    fields: FIELDS,
    ...extra,
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function put(
  type: string,
  rows: Record<string, unknown>[],
): Promise<string[]> {
  const written = await client.bulkItems({
    items: rows.map((properties) => ({ type, properties })),
    mode: "create_only",
  });
  expect(written.status, JSON.stringify(written.error)).toBe(200);
  const listed = await client.listItems({ type, limit: 200 });
  const byTitle = new Map(
    listed.data.data.map((item) => [item.properties.title, item.id]),
  );
  return rows.map((row) => byTitle.get(row.title) as string);
}

const BOOKS = [
  { title: "Dune", author: "Frank Herbert", year: 1965 },
  { title: "Emma", author: "Jane Austen", year: 1815 },
  { title: "Ulysses", author: "James Joyce", year: 1922 },
];

function lines(text: string): string[] {
  return text.trim().split(/\r?\n/);
}

function titles(text: string, format: string): string[] {
  if (format === "json") {
    return (JSON.parse(text) as { title: string }[]).map((row) => row.title);
  }
  if (format === "jsonl") {
    return lines(text).map(
      (line) => (JSON.parse(line) as { title: string }).title,
    );
  }
  return lines(text)
    .slice(1)
    .map((line) => line.split(format === "csv" ? "," : "\t")[1] as string);
}

beforeAll(async () => {
  server = await bootFreshServer("transfers-export");
  client = clientOf(server);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("an export of a type's items", () => {
  it("writes the items of a type in each format and answers the file with its type and name", async ({
    signal,
  }) => {
    const type = await typeOf("every-format");
    await put(type, BOOKS);

    for (const format of FORMATS) {
      const { transfer, text } = await exported(
        client,
        { type, format },
        signal,
      );
      expect(transfer.phase, format).toBe("completed");
      expect(transfer.kind).toBe("export");
      expect(transfer.report, format).toMatchObject({
        complete: true,
        stopped: null,
        format,
        records: 3,
        in_bin: 0,
        guarded_cells: 0,
      });
      expect(transfer.report?.file_name, format).toMatch(
        new RegExp(`\\.${format}$`),
      );
      const bytes = Buffer.from(text ?? "");
      expect(transfer.report?.size_bytes, format).toBe(bytes.length);
      expect(titles(text ?? "", format).sort(), format).toEqual([
        "Dune",
        "Emma",
        "Ulysses",
      ]);

      const file = await client.getTransferFile(transfer.id);
      expect(file.headers.get("content-type"), format).toBe(
        {
          csv: "text/csv; charset=utf-8",
          tsv: "text/tab-separated-values; charset=utf-8",
          json: "application/json",
          jsonl: "application/x-ndjson",
        }[format],
      );
      expect(file.headers.get("content-disposition"), format).toContain(
        `filename="${transfer.report?.file_name}"`,
      );
    }

    const csv = await exported(client, { type, format: "csv" }, signal);
    const made = await client.createExport({ type, format: "csv" });
    await expectMatchesSchema("POST", "/transfers", 202, made.data);
    const ended = await endedExport(client, made.data.id, signal);
    await expectMatchesSchema("GET", "/transfers/{id}", 200, ended);
    const refused = await client.getTransferFile("no-such-transfer");
    await expectMatchesSchema(
      "GET",
      "/transfers/{id}/file",
      404,
      refused.error,
    );
    expect(lines(csv.text ?? "")[0]).toBe(
      "id,title,author,year,tags,occurred_at",
    );
  });

  it("answers 400 to an export with no valid format, selection or guard", async () => {
    const type = await typeOf("refused-starts");
    const post = async (body: unknown): Promise<number> =>
      (
        await fetch(`${server.apiUrl}/transfers`, {
          method: "POST",
          headers: {
            Authorization: `Bearer ${server.workingKey}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify(body),
        })
      ).status;

    const refused: [string, unknown][] = [
      ["a workbook", { export: { type, format: "xlsx" } }],
      ["an unknown format", { export: { type, format: "pdf" } }],
      ["no format", { export: { type } }],
      ["no selection", { export: { format: "csv" } }],
      [
        "a type and a table",
        { export: { type, item: "x", table: "t", format: "csv" } },
      ],
      [
        "a type and a view",
        { export: { type, view: "x", format: "csv", filter: "a eq 1" } },
      ],
      [
        "a guard with json",
        { export: { type, format: "json", guard_formulas: true } },
      ],
      [
        "a guard with jsonl",
        { export: { type, format: "jsonl", guard_formulas: true } },
      ],
      [
        "an import and an export",
        {
          import: { type, name: "x", content: "a\n1\n", format: "csv" },
          export: { type, format: "csv" },
        },
      ],
      ["neither", {}],
    ];
    for (const [what, body] of refused) {
      expect(await post(body), what).toBe(400);
    }
    expect(
      await post({ export: { type, format: "csv", guard_formulas: true } }),
      "a guard with csv",
    ).toBe(202);
    expect(
      await post({ export: { type, format: "tsv", guard_formulas: true } }),
      "a guard with tsv",
    ).toBe(202);
  });

  it("answers a view with a filter 400 and says a view is exported as it is", async () => {
    const type = await typeOf("view-filter");
    for (const body of [
      { view: "x", filter: "properties.year lt 1950", format: "csv" },
      { view: "x", type, filter: "properties.year lt 1950", format: "csv" },
    ]) {
      const answer = await client.createExport(body);
      expect(answer.status).toBe(400);
      expect(answer.error?.error.message).toContain(
        "A view is exported as it is",
      );
    }
  });

  it("fails an export that names a wildcard or a list of types, or a type that is not registered, with no file", async ({
    signal,
  }) => {
    const first = await typeOf("one-type-a");
    const second = await typeOf("one-type-b");
    await put(first, [BOOKS[0]!]);
    await put(second, [BOOKS[1]!]);
    for (const named of ["user.*", `${first},${second}`]) {
      const refused = await exported(
        client,
        { type: named, format: "csv" },
        signal,
      );
      expect(refused.transfer.phase, named).toBe("failed");
      expect(refused.transfer.error?.code, named).toBe("invalid_export");
      expect(
        (await client.getTransferFile(refused.transfer.id)).status,
        named,
      ).toBe(404);
    }
    const missing = await exported(
      client,
      { type: "user.my type", format: "csv" },
      signal,
    );
    expect(missing.transfer.phase).toBe("failed");
    expect(missing.transfer.error?.code).toBe("type_not_found");
    expect((await client.getTransferFile(missing.transfer.id)).status).toBe(
      404,
    );
  });

  it("writes the items a filter matches, and a saved view's items in the view's order", async ({
    signal,
  }) => {
    const type = await typeOf("filtered");
    await put(type, BOOKS);

    const filtered = await exported(
      client,
      { type, filter: "properties.year lt 1950", format: "jsonl" },
      signal,
    );
    expect(filtered.transfer.report?.records).toBe(2);
    expect(titles(filtered.text ?? "", "jsonl").sort()).toEqual([
      "Emma",
      "Ulysses",
    ]);

    for (const direction of ["asc", "desc"] as const) {
      const made = await client.createView({
        title: `Books ${direction}`,
        query: { types: [type] },
        sort: [{ by: "properties.year", direction }],
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const viewed = await exported(
        client,
        { view: made.data.item.id, format: "jsonl" },
        signal,
      );
      expect(viewed.transfer.report?.records).toBe(3);
      const order = ["Emma", "Ulysses", "Dune"];
      expect(titles(viewed.text ?? "", "jsonl"), direction).toEqual(
        direction === "asc" ? order : [...order].reverse(),
      );
    }
  });

  it("writes the items a view lists, leaves out an item in the bin and reports none in the bin", async ({
    signal,
  }) => {
    const type = await typeOf("view-bin");
    const [, , binned] = await put(type, BOOKS);
    const view = await client.createView({
      title: "Books with a bin",
      query: { types: [type] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    expect((await client.trashItems([binned!])).ok).toBe(true);

    const { transfer, text } = await exported(
      client,
      { view: view.data.item.id, format: "jsonl" },
      signal,
    );
    expect(transfer.phase, JSON.stringify(transfer.error)).toBe("completed");
    expect(titles(text ?? "", "jsonl").sort()).toEqual(["Dune", "Emma"]);
    expect(transfer.report?.in_bin).toBe(0);
  });

  it("fails an export whose selection holds several types or no type, with no file", async ({
    signal,
  }) => {
    const first = await typeOf("several-a");
    const second = await typeOf("several-b");
    await put(first, [BOOKS[0]!]);
    await put(second, [BOOKS[1]!]);
    const made = await client.createView({
      title: "Two types",
      query: { types: [first, second] },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);

    const many = await exported(
      client,
      { view: made.data.item.id, format: "csv" },
      signal,
    );
    expect(many.transfer.phase).toBe("failed");
    expect(many.transfer.error?.code).toBe("invalid_export");
    expect(many.transfer.error?.message).toContain(first);
    expect(many.transfer.error?.message).toContain(second);
    expect((await client.getTransferFile(many.transfer.id)).status).toBe(404);

    const none = await typeOf("none-selected");
    const nothing = await client.createView({
      title: "Nothing",
      query: { types: [none] },
    });
    const empty = await exported(
      client,
      { view: nothing.data.item.id, format: "csv" },
      signal,
    );
    expect(empty.transfer.phase).toBe("failed");
    expect(empty.transfer.error?.code).toBe("invalid_export");
    expect((await client.getTransferFile(empty.transfer.id)).status).toBe(404);
  });
});

describe("an export of a table's rows", () => {
  it("writes the rows of a table", async ({ signal }) => {
    const type = await typeOf("with-table", {
      tables: {
        steps: {
          columns: { count: { type: "integer" }, note: { type: "string" } },
        },
      },
    });
    const [id] = await put(type, [BOOKS[0]!]);
    const wrote = await client.writeRows(id!, "steps", {
      operations: [
        { op: "put", values: { count: 1, note: "one" } },
        { op: "put", values: { count: 2, note: "two" } },
      ],
    });
    expect(wrote.status, JSON.stringify(wrote.error)).toBe(200);

    const csv = await exported(
      client,
      { item: id!, table: "steps", format: "csv" },
      signal,
    );
    expect(csv.transfer.report).toMatchObject({ records: 2, complete: true });
    const [head, ...rows] = lines(csv.text ?? "");
    expect(head).toBe("id,count,note");
    expect(rows.map((row) => row.split(",").slice(1).join(",")).sort()).toEqual(
      ["1,one", "2,two"],
    );

    const json = await exported(
      client,
      { item: id!, table: "steps", format: "json" },
      signal,
    );
    expect(
      (JSON.parse(json.text ?? "") as { count: number }[])
        .map((row) => row.count)
        .sort(),
    ).toEqual([1, 2]);
  });
});

describe("what an export leaves out", () => {
  it("writes archived items, leaves the bin out and counts it, and leaves subtypes out and counts them", async ({
    signal,
  }) => {
    const root = await typeOf("selection");
    const child = `user.${label("selection-child")}`;
    const made = await client.registerType({
      id: child,
      parent: root,
      fields: FIELDS,
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const [live, archived, binned] = await put(root, [
      { title: "Live", author: "A", year: 1 },
      { title: "Archived", author: "B", year: 2 },
      { title: "Binned", author: "C", year: 3 },
    ]);
    await put(child, [
      { title: "Child one", author: "D", year: 4 },
      { title: "Child two", author: "E", year: 5 },
    ]);
    expect(live).toBeDefined();
    const moved = await client.transitionItem(archived!, "archived");
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    expect((await client.trashItems([binned!])).ok).toBe(true);

    const { transfer, text } = await exported(
      client,
      { type: root, format: "jsonl" },
      signal,
    );
    expect(transfer.phase).toBe("completed");
    expect(titles(text ?? "", "jsonl").sort()).toEqual(["Archived", "Live"]);
    expect(transfer.report).toMatchObject({
      records: 2,
      in_bin: 1,
      left_out: { [child]: 2 },
    });
  });

  it("counts in the bin only items of the type an export by filter writes", async ({
    signal,
  }) => {
    const kept = await typeOf("bin-kept");
    const other = await typeOf("bin-other");
    const [, keptBinned] = await put(kept, [
      { title: "Kept", author: "A", year: 7341 },
      { title: "Kept binned", author: "A", year: 7341 },
    ]);
    const others = await put(other, [
      { title: "Other live", author: "B", year: 1 },
      { title: "Other one", author: "B", year: 7341 },
      { title: "Other two", author: "B", year: 7341 },
      { title: "Other three", author: "B", year: 7341 },
    ]);
    const trashed = await client.trashItems([keptBinned!, ...others.slice(1)]);
    expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);

    // The witness: an export of the other type counts its three items in the bin.
    const witness = await exported(
      client,
      { type: other, format: "jsonl" },
      signal,
    );
    expect(witness.transfer.phase).toBe("completed");
    expect(witness.transfer.report?.in_bin).toBe(3);

    const { transfer, text } = await exported(
      client,
      { filter: "properties.year eq 7341", format: "jsonl" },
      signal,
    );
    expect(transfer.phase, JSON.stringify(transfer.error)).toBe("completed");
    expect(titles(text ?? "", "jsonl")).toEqual(["Kept"]);
    expect(transfer.report).toMatchObject({
      type: kept,
      records: 1,
      in_bin: 1,
    });
  });

  it("writes only a header, or an empty list, when nothing is selected", async ({
    signal,
  }) => {
    const type = await typeOf("nothing");
    const csv = await exported(client, { type, format: "csv" }, signal);
    expect(csv.transfer.report).toMatchObject({ records: 0, complete: true });
    expect(lines(csv.text ?? "")).toEqual([
      "id,title,author,year,tags,occurred_at",
    ]);
    const tsv = await exported(client, { type, format: "tsv" }, signal);
    expect(lines(tsv.text ?? "")).toHaveLength(1);
    const json = await exported(client, { type, format: "json" }, signal);
    expect(JSON.parse(json.text ?? "")).toEqual([]);
    const jsonl = await exported(client, { type, format: "jsonl" }, signal);
    expect(
      jsonl.transfer.error,
      JSON.stringify(jsonl.transfer),
    ).toBeUndefined();
    expect(jsonl.text).toBe("");
    expect(jsonl.transfer.report?.size_bytes).toBe(0);

    const holder = await typeOf("nothing-table", {
      tables: { steps: { columns: { count: { type: "integer" } } } },
    });
    const [id] = await put(holder, [BOOKS[0]!]);
    const rows = await exported(
      client,
      { item: id!, table: "steps", format: "csv" },
      signal,
    );
    expect(lines(rows.text ?? "")).toEqual(["id,count"]);
    expect(rows.transfer.report?.records).toBe(0);
  });
});

describe("cells a spreadsheet may run as formulas", () => {
  it("guards cells that start as formulas when asked and counts them, and writes them as they are when not", async ({
    signal,
  }) => {
    const type = await typeOf("formulas");
    await put(type, [
      { title: "=1+1", author: "Plain", year: 1 },
      { title: "+SUM(A1)", author: "-cmd", year: 2 },
      { title: "Fine", author: "@home", year: 3 },
    ]);

    const guarded = await exported(
      client,
      { type, format: "csv", guard_formulas: true },
      signal,
    );
    expect(guarded.transfer.report).toMatchObject({
      formula_cells: 4,
      guarded_cells: 4,
    });
    expect(guarded.text).toContain("'=1+1");
    expect(guarded.text).toContain("'+SUM(A1)");
    expect(guarded.text).toContain("'-cmd");
    expect(guarded.text).toContain("'@home");

    const bare = await exported(client, { type, format: "tsv" }, signal);
    expect(bare.transfer.report).toMatchObject({
      formula_cells: 4,
      guarded_cells: 0,
    });
    expect(bare.text).toContain("\t=1+1\t");
    expect(bare.text).not.toContain("'=1+1");

    const json = await exported(client, { type, format: "json" }, signal);
    expect(json.transfer.report).toMatchObject({
      formula_cells: 4,
      guarded_cells: 0,
    });
    expect(json.text).toContain('"=1+1"');
  });

  it("reads back as nothing to change, for values with commas, quotes, line breaks and a leading equals sign", async ({
    signal,
  }) => {
    const type = await typeOf("roundtrip");
    const as = label("back");
    await put(type, [
      { title: "Plain", author: "Jane Austen", year: 1815 },
      { title: "Commas, and more", author: 'She said "no"', year: 1 },
      { title: "Line one\nline two", author: "Carriage\r\nreturn", year: 2 },
      { title: "=1+1", author: "+plus", year: 3 },
    ]);

    for (const format of FORMATS) {
      const { transfer, text } = await exported(
        client,
        { type, format },
        signal,
      );
      expect(transfer.report?.records, format).toBe(4);
      const blob = await upload(client, text ?? "", "text/plain");
      const back = await start(client, { type, name: as, blob, format });
      const previewed = await settled(
        client,
        back.id,
        ["previewed", "failed"],
        signal,
      );
      expect(previewed.phase, format).toBe("previewed");
      expect(previewed.preview?.counts, format).toEqual({
        new: 0,
        changed: 0,
        unchanged: 4,
        refused: 0,
      });
      await client.cancelTransfer(back.id);
    }
  });
});

describe("the file of an export", () => {
  it("answers the file only to the credential that started the export", async ({
    signal,
  }) => {
    const type = await typeOf("served");
    await put(type, BOOKS);
    const input: TransferExport = { type, format: "csv" };
    const { transfer, text } = await exported(client, input, signal);
    expect(text).toBeDefined();

    const maintainer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "export-other",
        source: "export-other",
        type_permissions: { [type]: "write" },
        edge_permissions: {},
        metadata_permissions: {},
        permissions: [],
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const other = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.body.key as string,
    });
    for (const [who, caller] of [
      ["a maintainer", maintainer],
      ["another key", other],
    ] as const) {
      const refused = await caller.getTransferFile(transfer.id);
      expect(refused.status, who).toBe(404);
      expect(refused.error?.error.code, who).toBe("transfer_not_found");
      expect((await caller.getExport(transfer.id)).status, who).toBe(404);
    }

    // The file is the transfer's, so no blob door gives it.
    const hash = `sha256:${createHash("sha256")
      .update(Buffer.from(text ?? ""))
      .digest("hex")}`;
    const blob = await client.downloadBlob(hash);
    expect(blob.status).toBe(404);

    const unknown = await client.getTransferFile("not-a-transfer");
    expect(unknown.status).toBe(404);

    const imported = await start(client, {
      type,
      name: label("an-import"),
      match_key: "title",
      content: "title\nOne\n",
      format: "csv",
      confirm: true,
    });
    await settled(client, imported.id, ["completed", "failed"], signal);
    const none = await client.getTransferFile(imported.id);
    expect(none.status).toBe(404);
    expect(none.error?.error.code).toBe("transfer_file_not_found");

    const canceled = await startExport(client, input);
    await endedExport(client, canceled.id, signal);
  });

  it("answers the file only while the credential that started the export may still read what it holds", async ({
    signal,
  }) => {
    const maintainer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const type = await typeOf("still-readable", {
      tables: { steps: { columns: { count: { type: "integer" } } } },
    });
    const [host] = await put(type, [BOOKS[0]!]);
    expect(
      (
        await client.writeRows(host!, "steps", {
          operations: [{ op: "put", values: { count: 1 } }],
        })
      ).status,
    ).toBe(200);
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "export-narrowed",
        source: "export-narrowed",
        type_permissions: { "*": "read" },
        edge_permissions: {},
        metadata_permissions: {},
        permissions: [],
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const own = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.body.key as string,
    });
    const view = await client.createView({
      title: "Still readable",
      query: { types: [type] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);

    const inputs: [string, TransferExport][] = [
      ["a type", { type, format: "csv" }],
      ["a view", { view: view.data.item.id, format: "csv" }],
      ["a table", { item: host!, table: "steps", format: "csv" }],
    ];
    const made: [string, string][] = [];
    for (const [what, input] of inputs) {
      const { transfer } = await exported(own, input, signal);
      expect(transfer.phase, `${what}: ${JSON.stringify(transfer.error)}`).toBe(
        "completed",
      );
      expect((await own.getTransferFile(transfer.id)).status, what).toBe(200);
      made.push([what, transfer.id]);
    }

    const narrowed = await maintainer.updateKey(minted.body.id as string, {
      type_permissions: {},
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
    for (const [what, id] of made) {
      expect((await own.getExport(id)).status, what).toBe(200);
      const file = await own.getTransferFile(id);
      expect(file.status, what).toBe(404);
      expect(file.error?.error.code, what).toBe("transfer_file_not_found");
    }
  });
  it("answers a connector key the file of an export of its own items once it no longer reads the type, and no file once the export holds another source's items", async ({
    signal,
  }) => {
    const owner = (
      await mint(
        server,
        label("owner"),
        ["schema.write", "connectors.manage", "keys.manage"],
        { "*": "write" },
      )
    ).client;
    const plugin = await installed(owner);
    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, 0),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    const reader = await connectorKey(server, plugin, {
      type_permissions: {
        [plugin.ticket]: "read",
        [`${plugin.source}.*`]: "write",
      },
    });
    const made = async (by: MarfaClient, title: string) => {
      const created = await by.createItem({
        type: plugin.ticket,
        properties: { title, reporter: "someone" },
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
    };
    await made(reader.client, "Mine");
    const input: TransferExport = { type: plugin.ticket, format: "json" };
    const own = await exported(reader.client, input, signal);
    expect(own.transfer.phase).toBe("completed");
    expect(titles(own.text!, "json")).toEqual(["Mine"]);

    await made(owner, "Theirs");
    const whole = await exported(reader.client, input, signal);
    expect(whole.transfer.phase).toBe("completed");
    expect(titles(whole.text!, "json").sort()).toEqual(["Mine", "Theirs"]);

    const narrowed = await local(server).updateKey(reader.id, {
      type_permissions: { [`${plugin.source}.*`]: "write" },
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);

    const served = await reader.client.getTransferFile(own.transfer.id);
    expect(served.status, JSON.stringify(served.error)).toBe(200);
    const shown = await reader.client.getExport(own.transfer.id);
    expect(shown.status).toBe(200);
    expect(shown.data.withheld).toBeFalsy();
    expect(shown.data.report).toBeDefined();

    const refused = await reader.client.getTransferFile(whole.transfer.id);
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("transfer_file_not_found");
  });
});
