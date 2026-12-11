import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  BindingDevice,
  type BindingItem,
} from "../../device/binding-adapter.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import {
  asStoreBeforeLastActivity,
  requireBinary,
  requireModule,
} from "./harness.js";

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

const AHEAD = "clock-offset=60000";

async function queuedAhead(
  write: () => PromiseLike<Outcome<{ queuedAt: string }>>,
): Promise<string> {
  await device.fault(AHEAD);
  try {
    return value(await write()).queuedAt;
  } finally {
    await device.fault(null);
  }
}

// A failed try leaves its writes queued or the items moved, which the retry would start from.
it(
  "shows a waiting row write's time, then the server's last_activity_at once answered though the device clock runs ahead, never moved back by an older rows.changed",
  { retry: 0 },
  async () => {
    const before = await held();
    await putRow(other, ids.theirs!, "theirs");
    await putRow(other, ids.mine!, "theirs, before mine");
    const elsewhere = await servedTimes();
    // The witness: the other writers' changes moved each item on the server.
    for (const id of [ids.theirs!, ids.mine!]) {
      expect(elsewhere[id]).not.toBe(before[id]);
    }

    value(
      await device.call("writeRows", ids.theirs!, "lines", [
        { op: "put", id: uuidv7(), values: { note: "mine, on theirs" } },
      ]),
    );
    value(await device.drain());
    const ownAnswered = await servedTimes();
    expect(elsewhere[ids.theirs!]! < ownAnswered[ids.theirs!]!).toBe(true);
    const settled = await held();
    expect(settled[ids.theirs!]).toBe(ownAnswered[ids.theirs!]);

    // Changed after the copy last read the server, and read by it only at the catch-up below.
    const read = await working.getItem(ids.note!);
    const edited = await other.updateItem(ids.note!, {
      properties: { title: "note, edited elsewhere" },
      version: read.data.item.version,
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);
    const noteElsewhere = (await servedTimes())[ids.note!];
    // The witness: the other writer's change moved the note on the server and the copy has not seen it yet.
    expect(noteElsewhere).not.toBe(before[ids.note!]);
    expect((await held())[ids.note!]).toBe(before[ids.note!]);

    const queuedAt = await queuedAhead(() =>
      device.call<{ queuedAt: string }>("writeRows", ids.mine!, "lines", [
        { op: "put", id: uuidv7(), values: { note: "mine" } },
      ]),
    );
    expect(elsewhere[ids.mine!]! < queuedAt).toBe(true);
    expect((await held())[ids.mine!]).toBe(queuedAt);

    value(await device.catchUp());
    const caughtUp = await held();
    expect(caughtUp[ids.note!]).toBe(noteElsewhere);
    expect(
      caughtUp[ids.theirs!],
      "a rows.changed older than the time held moved it back",
    ).toBe(ownAnswered[ids.theirs!]);
    expect(
      caughtUp[ids.mine!],
      "a rows.changed older than a waiting write moved it back",
    ).toBe(queuedAt);

    const drained = value(await device.drain());
    expect(drained.verdicts.map((verdict) => verdict.verdict?.verdict)).toEqual(
      ["accepted"],
    );
    const answered = await servedTimes();
    // The witness: the device stamped the write after the server's answer time.
    expect(answered[ids.mine!]! < queuedAt).toBe(true);
    expect((await held())[ids.mine!]).toBe(answered[ids.mine!]);

    value(await device.catchUp());
    expect(await held()).toEqual(await servedTimes());
  },
);

// A failed try leaves its write queued or the item moved, which the retry would start from.
it(
  "shows a waiting item write's time, then the last_activity_at of the item the server answered though the device clock runs ahead",
  { retry: 0 },
  async () => {
    const before = await held();
    const version = value(await device.get(ids.book!))!.version;
    const queuedAt = await queuedAhead(() =>
      device.updateItem(ids.book!, {
        properties: { title: "book, edited here", body: "" },
        baseVersion: version,
      }),
    );
    expect(before[ids.book!]! < queuedAt).toBe(true);
    expect((await held())[ids.book!]).toBe(queuedAt);

    const drained = value(await device.drain());
    expect(drained.verdicts.map((verdict) => verdict.verdict?.verdict)).toEqual(
      ["accepted"],
    );
    const answered = await servedTimes();
    // The witness: the device stamped the write after the server's answer time.
    expect(answered[ids.book!]! < queuedAt).toBe(true);
    expect((await held())[ids.book!]).toBe(answered[ids.book!]);
  },
);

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

it("holds the server's last_activity_at on a copy upgraded from before it held it, once the refill the upgrade owes has run", async () => {
  const id = await make(LEDGER, "written before the upgrade");
  await putRow(working, id, "after the item's own last change");
  const read = await working.getItem(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const updatedAt = read.data.item.updated_at ?? "";
  const lastActivityAt = read.data.item.last_activity_at ?? "";
  expect(updatedAt).not.toBe("");
  expect(updatedAt < lastActivityAt).toBe(true);

  const copy = new CliDevice({
    binary: requireBinary(),
    store: newStore("last-activity-upgrade"),
    url: server.apiUrl,
    key: server.workingKey,
  });
  value(await copy.hydrate([LEDGER], "library"));
  expect(value(await copy.get(id)).last_activity_at).toBe(lastActivityAt);
  asStoreBeforeLastActivity(copy.store);

  expect(value(await copy.status()).hydration).toBe("stale");
  // The witness: the upgraded copy stands in with the item's own last change until it reads the item again.
  expect(value(await copy.get(id)).last_activity_at).toBe(updatedAt);
  const refill = value(await copy.hydrate([LEDGER], "library"));
  expect(refill.in_place).toBe(true);
  expect(value(await copy.get(id)).last_activity_at).toBe(lastActivityAt);
});

// A failed try leaves writes queued, which the retry would start from.
it(
  "shows no time from a waiting edge write, extension write or undo, and the time of a waiting tag or state write, though the device clock runs ahead",
  { retry: 0 },
  async () => {
    const note = ids.note!;
    const mine = ids.mine!;
    const rows = await other.writeRows(mine, "lines", {
      operations: [{ op: "put", id: uuidv7(), values: { note: "to undo" } }],
    });
    expect(rows.status, JSON.stringify(rows.error)).toBe(200);
    const batch = (rows.data as unknown as { batch: string }).batch;
    value(await device.catchUp());
    const before = await held();
    expect(before).toEqual(await servedTimes());

    const waits = async (write: () => Promise<{ queuedAt: string }>) => {
      await device.fault(AHEAD);
      try {
        return (await write()).queuedAt;
      } finally {
        await device.fault(null);
      }
    };
    const undoneAt = await waits(async () =>
      value(
        await device.call<{ queuedAt: string }>(
          "undoRows",
          mine,
          "lines",
          batch,
        ),
      ),
    );
    const linkedAt = await waits(async () =>
      value(
        await device.call<{ queuedAt: string }>("createEdge", {
          fromId: note,
          toId: ids.book!,
          edgeType: "references",
        }),
      ),
    );
    const extendedAt = await waits(async () =>
      value(
        await device.call<{ queuedAt: string }>(
          "writeExtension",
          note,
          "app.activity",
          { v: 1 },
        ),
      ),
    );
    // The witness: each of the three was queued after the time the copy shows, so a copy that counted one would show it.
    for (const at of [undoneAt, linkedAt, extendedAt]) {
      expect(before[note]! < at).toBe(true);
    }
    expect(await held()).toEqual(before);

    const taggedAt = await waits(async () =>
      value(
        await device.call<{ queuedAt: string }>("addTag", note, "activity"),
      ),
    );
    expect((await held())[note]).toBe(taggedAt);
    const movedAt = await waits(async () =>
      value(
        await device.call<{ queuedAt: string }>(
          "transitionItem",
          note,
          "archived",
          null,
        ),
      ),
    );
    expect(taggedAt < movedAt).toBe(true);
    // An archived item is out of a default listing, so it is read by its ID.
    expect(value(await device.get(note))!.lastActivityAt).toBe(movedAt);

    value(await device.drain());
    value(await device.catchUp());
    expect(await held()).toEqual(await servedTimes());
  },
);

it("takes the server's last_activity_at for a tag or a state change at the version it holds, past the time of a row change", async () => {
  const id = await make(LEDGER, "tagged and archived after a row change");
  await putRow(other, id, "before the tag");
  value(await device.catchUp());
  const rowed = await working.getItem(id);
  expect(rowed.status, JSON.stringify(rowed.error)).toBe(200);
  const version = rowed.data.item.version;
  // The witness: the device holds a row's time, later than the item's own last change.
  expect(rowed.data.item.updated_at! < rowed.data.item.last_activity_at!).toBe(
    true,
  );
  expect(value(await device.get(id))!.lastActivityAt).toBe(
    rowed.data.item.last_activity_at,
  );

  const changes = {
    tag: () => other.addTags(id, ["activity"]),
    archive: () => other.transitionItem(id, "archived"),
  };
  for (const [change, write] of Object.entries(changes)) {
    const written = await write();
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const read = await working.getItem(id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    const { item } = read.data;
    // The witness: the server moved both times together and kept the version.
    expect(item.version, change).toBe(version);
    expect(item.last_activity_at, change).toBe(item.updated_at);
    expect(rowed.data.item.last_activity_at! < item.last_activity_at!).toBe(
      true,
    );
    value(await device.catchUp());
    const held = value(await device.get(id))!;
    expect(held.version, change).toBe(version);
    expect(held.lastActivityAt, change).toBe(item.last_activity_at);
  }
});
