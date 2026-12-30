import { randomUUID } from "node:crypto";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { Transfer, TransferImport } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import {
  ENDED,
  HOLD,
  countItems,
  settled,
  sourceOf,
  start,
  upload,
} from "../../utils/transfers.js";

const MIB = 1024 * 1024;
const DEFAULTS = {
  max_request_bytes: MIB,
  max_bulk_request_bytes: 16 * MIB,
};
type Sizes = Partial<typeof DEFAULTS>;

// A server of its own: both settings reach every request the instance takes.
let server: FreshServer;
let client: MarfaClient;
let operator: MarfaClient;

async function sizes(set: Sizes): Promise<void> {
  const changed = await operator.patchConfig(set);
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
}

beforeAll(async () => {
  server = await bootFreshServer("transfers-request-limits", DISK_ONLY);
  ({ working: client, operator } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

// A failed try leaves the writes held and the limits low, and a retry would meet both.
afterEach(async () => {
  await server.clearFault(HOLD.betweenWrites);
  await sizes(DEFAULTS);
});
afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

const name = () => `sizes-${randomUUID().slice(0, 8)}`;
const words = (length: number) => "w".repeat(length);
const notes = (records: number, length = 1_000) =>
  [
    "Ref,Title,Body",
    ...Array.from(
      { length: records },
      (_, at) => `K${String(at)},N ${String(at)},${words(length)}`,
    ),
  ].join("\n");
const asNotes = () => ({
  format: "csv",
  type: "core.note",
  name: name(),
  match_key: "Ref",
});

async function previewed(
  input: TransferImport,
  signal: AbortSignal,
): Promise<Transfer> {
  const { id } = await start(client, input);
  const preview = await settled(client, id, ["previewed", ...ENDED], signal);
  expect(preview.phase, JSON.stringify(preview.error)).toBe("previewed");
  return preview;
}

async function written(id: string, signal: AbortSignal): Promise<Transfer> {
  const confirmed = await client.confirmTransfer(id);
  expect(confirmed.status, JSON.stringify(confirmed.error)).toBe(202);
  return settled(client, id, ENDED, signal);
}

// The start of an import is itself held to the setting, so each file is uploaded, previewed and only then met by the lowered one.
async function importedUnder(
  set: Sizes,
  content: string,
  input: TransferImport,
  signal: AbortSignal,
): Promise<Transfer> {
  await sizes(DEFAULTS);
  const blob = await upload(client, content);
  const preview = await previewed({ ...input, blob }, signal);
  expect(preview.preview?.counts.refused).toBe(0);
  await sizes(set);
  const ended = await written(preview.id, signal);
  await sizes(DEFAULTS);
  return ended;
}

const outcome = (ended: Transfer) => ({
  phase: ended.phase,
  error: ended.error,
  created: ended.report?.created,
  complete: ended.report?.complete,
});
const whole = (created: number) => ({
  phase: "completed",
  error: undefined,
  created,
  complete: true,
});

describe("an import larger than one request may be", () => {
  it("saves every item, at a limit its pages fit and at limits far below them", async ({
    signal,
  }) => {
    for (const max_bulk_request_bytes of [2 * MIB, 200_000, 5_000]) {
      const ended = await importedUnder(
        { max_bulk_request_bytes },
        notes(300),
        asNotes(),
        signal,
      );
      expect(outcome(ended), String(max_bulk_request_bytes)).toEqual(
        whole(300),
      );
    }
  });

  it("saves every row of a table", async ({ signal }) => {
    const ended = await importedUnder(
      { max_request_bytes: 50_000 },
      notes(300),
      { format: "csv", new_table: name() },
      signal,
    );
    expect(outcome(ended)).toEqual(whole(300));
  });

  it("saves every item with its link", async ({ signal }) => {
    await sizes(DEFAULTS);
    const list = asNotes();
    const targets = await previewed(
      { ...list, content: notes(300, 1) },
      signal,
    );
    expect(outcome(await written(targets.id, signal))).toEqual(whole(300));

    const content = [
      "Ref,Title,About",
      ...Array.from(
        { length: 300 },
        (_, at) => `L${String(at)},Linked ${String(at)},K${String(at)}`,
      ),
    ].join("\n");
    const blob = await upload(client, content);
    // Lowered before the start, so the lookups of the preview are held to it too.
    await sizes({ max_request_bytes: 2_000 });
    const linking = await previewed(
      {
        ...asNotes(),
        blob,
        links: [`About=about:${sourceOf("core.note", list.name)}`],
      },
      signal,
    );
    const ended = await written(linking.id, signal);
    await sizes(DEFAULTS);
    expect(outcome(ended)).toEqual(whole(300));
    expect(ended.report?.undo?.added_links).toHaveLength(300);
  });

  it("saves every record that fits when a limit is lowered between its writes", async ({
    signal,
  }) => {
    await sizes({ ...DEFAULTS, max_bulk_request_bytes: 100_000 });
    const input = asNotes();
    const preview = await previewed({ ...input, content: notes(300) }, signal);
    await server.setFault(`${HOLD.betweenWrites}=3`);
    const confirmed = await client.confirmTransfer(preview.id);
    expect(confirmed.status).toBe(202);
    await server.waitForHold(HOLD.betweenWrites, signal);
    const source = sourceOf("core.note", input.name);
    const before = await countItems(client, "core.note", source);
    expect(before).toBeGreaterThan(0);
    expect(before).toBeLessThan(300);
    await sizes({ max_bulk_request_bytes: 5_000 });
    await server.clearFault(HOLD.betweenWrites);
    const ended = await settled(client, preview.id, ENDED, signal);
    await sizes(DEFAULTS);
    expect(outcome(ended)).toEqual(whole(300));
    expect(await countItems(client, "core.note", source)).toBe(300);
  });

  it("lists a saved record whose link is larger than a request may be, naming the limit and its setting", async ({
    signal,
  }) => {
    await sizes(DEFAULTS);
    const list = asNotes();
    const target = await previewed({ ...list, content: notes(1) }, signal);
    expect(outcome(await written(target.id, signal))).toEqual(whole(1));
    const ended = await importedUnder(
      { max_request_bytes: 200 },
      "Ref,Title,About\n1,Linked,K0\n2,Alone,",
      {
        ...asNotes(),
        links: [`About=about:${sourceOf("core.note", list.name)}`],
      },
      signal,
    );
    expect(ended.phase).toBe("completed");
    expect(ended.report).toMatchObject({ created: 2, complete: false });
    expect(ended.report?.links_not_written).toEqual([
      expect.objectContaining({
        key: "1",
        note: expect.stringMatching(/200 bytes.*max_request_bytes/),
      }),
    ]);
  });

  it("refuses in the preview a record whose link names more text than a lookup may hold", async ({
    signal,
  }) => {
    await sizes(DEFAULTS);
    const blob = await upload(
      client,
      `Ref,Title,About\n1,Linked,${words(900)}\n2,Alone,`,
    );
    await sizes({ max_request_bytes: 600 });
    const preview = await previewed(
      { ...asNotes(), blob, links: ["About=about:core.note"] },
      signal,
    );
    await sizes(DEFAULTS);
    expect(preview.preview?.counts).toMatchObject({ new: 1, refused: 1 });
    const refused = preview.preview?.records.filter(
      (record) => record.outcome === "refused",
    );
    expect(JSON.stringify(refused)).toMatch(/600 bytes.*max_request_bytes/);
    expect((await client.cancelTransfer(preview.id)).status).toBe(200);
  });

  it("fails a record larger than a request may be alone, naming the limit and its setting", async ({
    signal,
  }) => {
    const content = `Ref,Title,Body\n1,A,short\n2,B,${words(5_000)}\n3,C,short`;
    const ended = await importedUnder(
      { max_bulk_request_bytes: 3_000 },
      content,
      asNotes(),
      signal,
    );
    expect(ended.phase).toBe("completed");
    expect(ended.report).toMatchObject({ created: 2, complete: false });
    expect(ended.report?.failed).toEqual([
      expect.objectContaining({
        key: "2",
        note: expect.stringMatching(/3000 bytes.*max_bulk_request_bytes/),
      }),
    ]);
  });

  it("holds a record to the lowest limit its import met, though the limit is raised before the import ends", async ({
    signal,
  }) => {
    const content = `${notes(300)}\nLast,Long,${words(8_000)}`;
    const preview = await previewed({ ...asNotes(), content }, signal);
    await sizes({ max_bulk_request_bytes: 5_000 });
    await server.setFault(`${HOLD.betweenWrites}=5`);
    expect((await client.confirmTransfer(preview.id)).status).toBe(202);
    await server.waitForHold(HOLD.betweenWrites, signal);
    await sizes(DEFAULTS);
    await server.clearFault(HOLD.betweenWrites);
    const ended = await settled(client, preview.id, ENDED, signal);
    expect(ended.phase).toBe("completed");
    expect(ended.report).toMatchObject({ created: 300, complete: false });
    expect(ended.report?.failed).toEqual([
      expect.objectContaining({
        key: "Last",
        note: expect.stringMatching(/5000 bytes.*max_bulk_request_bytes/),
      }),
    ]);
  });

  it("says to import again only where a second import finds what the first saved", async ({
    signal,
  }) => {
    const content = `Ref,Title,Body\n1,A,short\n2,B,${words(5_000)}`;
    const note = async (input: TransferImport) => {
      const ended = await importedUnder(
        { max_request_bytes: 3_000, max_bulk_request_bytes: 3_000 },
        content,
        input,
        signal,
      );
      expect(ended.report).toMatchObject({ created: 1, complete: false });
      return ended.report?.failed?.[0]?.note;
    };
    expect(await note(asNotes())).toContain("import the file again");
    const table = await note({ format: "csv", new_table: name() });
    expect(table).toMatch(/3000 bytes.*max_request_bytes/);
    expect(table).not.toContain("again");
  });
});
