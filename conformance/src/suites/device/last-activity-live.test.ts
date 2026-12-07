import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  BindingDevice,
  type BindingItem,
} from "../../device/binding-adapter.js";
import { newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import { requireModule } from "./harness.js";

const LEDGER = "user.last-activity-ledger";
const TYPES = ["core.note", "core.media.book", LEDGER];
const directions = ["asc", "desc"] as const;

let server: FreshServer;
let working: MarfaClient;
let other: MarfaClient;
let device: BindingDevice;
let source: string;
const ids: Record<string, string> = {};

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function make(type: string, title: string): Promise<string> {
  const made = await working.createItem({
    type,
    tier: "library",
    properties: { title, body: "" },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  source = made.data.item.source ?? "";
  return made.data.item.id;
}

async function served(
  direction: "asc" | "desc",
): Promise<{ id: string; last_activity_at: string }[]> {
  const page = await working.listItems({
    source,
    sort: "last_activity_at",
    direction,
    limit: 100,
  });
  expect(page.ok, JSON.stringify(page.error)).toBe(true);
  expect(page.data.next_cursor ?? null).toBeNull();
  return page.data.data.map(({ id, last_activity_at }) => ({
    id,
    last_activity_at: last_activity_at ?? "",
  }));
}

async function held(): Promise<Record<string, string>> {
  const listing = value(
    await device.call<{ items: BindingItem[] }>("list", { source }),
  );
  return Object.fromEntries(
    listing.items.map((item) => [item.id, item.lastActivityAt]),
  );
}

async function servedTimes(): Promise<Record<string, string>> {
  return Object.fromEntries(
    (await served("asc")).map((item) => [item.id, item.last_activity_at]),
  );
}

beforeAll(async () => {
  server = await bootFreshServer("device-last-activity");
  ({ working } = clientsFor(server));
  other = await everythingClient(server);
  const registered = await working.registerType({
    id: LEDGER,
    fields: { title: { type: "string" }, body: { type: "string" } },
    tables: { lines: { columns: { note: { type: "string" } } } },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  ids.note = await make("core.note", "note");
  ids.book = await make("core.media.book", "book");
  ids.theirs = await make(LEDGER, "written elsewhere");
  ids.mine = await make(LEDGER, "written here");
  // No write door gives two items one last_activity_at, but an archive may. The pair is written in ascending ID order, so a tie that fell to the order of the writes would not come out descending.
  const tied = [uuidv7(), uuidv7()].sort();
  const restored = await clientsFor(server).local.restoreArchive(
    itemsArchive(
      tied.map((id, index) => ({
        id,
        type: "core.note",
        source,
        tier: "library",
        properties: { title: `tied ${String(index)}`, body: "" },
        created_at: "2020-01-01T00:00:00.000Z",
        updated_at: `2020-01-0${String(2 + index)}T00:00:00.000Z`,
        last_activity_at: "2020-02-01T00:00:00.000Z",
      })),
    ),
  );
  expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
  [ids.tiedFirst, ids.tiedSecond] = tied as [string, string];

  device = await BindingDevice.start({
    module: requireModule(),
    store: newStore("last-activity"),
    url: server.apiUrl,
    key: server.workingKey,
  });
  value(await device.hydrate(TYPES, "library"));
  value(await device.call("holdTable", LEDGER, "lines"));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await device?.close();
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

it("holds the last_activity_at the server answered for each item it hydrated", async () => {
  const times = await servedTimes();
  expect(Object.keys(times)).toHaveLength(6);
  expect(await held()).toEqual(times);
});

async function putRow(
  by: MarfaClient,
  item: string,
  note: string,
): Promise<void> {
  const written = await by.writeRows(item, "lines", {
    operations: [{ op: "put", id: uuidv7(), values: { note } }],
  });
  expect(written.status, JSON.stringify(written.error)).toBe(200);
}

it("moves last_activity_at to the server's on rows.changed and on a row batch answer, never back", async () => {
  const before = await held();
  await putRow(other, ids.theirs!, "theirs");
  await putRow(other, ids.mine!, "theirs, before mine");
  const read = await working.getItem(ids.note!);
  const edited = await other.updateItem(ids.note!, {
    properties: { title: "note, edited elsewhere" },
    version: read.data.item.version,
  });
  expect(edited.status, JSON.stringify(edited.error)).toBe(200);
  const elsewhere = await servedTimes();
  // The server and the device read one clock to the millisecond, so the write below is queued after the server stamped the row above.
  await new Promise((resolve) => setTimeout(resolve, 5));
  const queued = value(
    await device.call<{ queuedAt: string }>("writeRows", ids.mine!, "lines", [
      { op: "put", id: uuidv7(), values: { note: "mine" } },
    ]),
  );
  expect((await held())[ids.mine!]).toBe(queued.queuedAt);
  // The witness: the other writers' changes moved each item on the server, and the copy has not seen them yet.
  for (const id of [ids.theirs!, ids.mine!, ids.note!]) {
    expect(elsewhere[id]).not.toBe(before[id]);
  }
  expect(elsewhere[ids.mine!]! < queued.queuedAt).toBe(true);

  value(await device.catchUp());
  const caughtUp = await held();
  expect(caughtUp[ids.theirs!]).toBe(elsewhere[ids.theirs!]);
  expect(caughtUp[ids.note!]).toBe(elsewhere[ids.note!]);
  expect(
    caughtUp[ids.mine!],
    "a rows.changed older than the time held moved it back",
  ).toBe(queued.queuedAt);

  const drained = value(await device.drain());
  expect(drained.verdicts.map((verdict) => verdict.verdict?.verdict)).toEqual([
    "accepted",
  ]);
  const answered = await servedTimes();
  expect(answered[ids.mine!]! > queued.queuedAt).toBe(true);
  expect((await held())[ids.mine!]).toBe(answered[ids.mine!]);

  value(await device.catchUp());
  expect(await held()).toEqual(await servedTimes());
});

it("lists and lists IDs by last_activity_at in the server's order, a tie by id in the sort's direction", async () => {
  for (const direction of directions) {
    const order = (await served(direction)).map((item) => item.id);
    expect(order).toHaveLength(6);
    const sort = { field: "last_activity_at", direction };
    const listed = value(
      await device.call<{ items: BindingItem[] }>("list", { source }, sort),
    );
    expect(
      listed.items.map((item) => item.id),
      direction,
    ).toEqual(order);
    const listedIds = value(
      await device.call<{ ids: string[] }>("listIds", { source }, sort),
    );
    expect(listedIds.ids, direction).toEqual(order);
    const tie = [ids.tiedFirst, ids.tiedSecond];
    expect(order.filter((id) => tie.includes(id))).toEqual(
      direction === "asc" ? tie : [...tie].reverse(),
    );
  }
  // The witness: the order is not the order of updated_at, so a copy sorting by that would fail above.
  const byUpdated = value(
    await device.call<{ items: BindingItem[] }>(
      "list",
      { source },
      { field: "updated_at", direction: "asc" },
    ),
  ).items.map((item) => item.id);
  expect(byUpdated).not.toEqual((await served("asc")).map((item) => item.id));
});
