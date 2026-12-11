import { DatabaseSync } from "node:sqlite";
import { afterEach, describe, expect, it } from "vitest";
import { bindingHarness } from "./binding.shared.js";
import {
  type BindingHarness,
  type Harness,
  hydratedHarness,
  scriptHydration,
  scriptWrites,
  startHarness,
} from "./harness.js";
import {
  answers,
  bulkGetOf,
  certifiedRead,
  copyHeadRead,
  copyHeldLog,
  copyItemEvent,
  copyReplay,
  type WireItemOptions,
  wireItem,
} from "../../device/marfa-answers.js";
import { BUILT_FOR, type Responder } from "../../device/scripted-server.js";

const NOTE = { type: "core.note", source: "connector.calendar" };
const MINUTE = 60;

let harness: Harness | undefined;
let bound: BindingHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  await bound?.stop();
  harness = undefined;
  bound = undefined;
});

function withStore(path: string, change: (store: DatabaseSync) => void): void {
  const store = new DatabaseSync(path);
  try {
    change(store);
  } finally {
    store.close();
  }
}

function lastRead(device: Harness["device"], minutes: number): void {
  const at = Math.floor(Date.now() / 1000) - minutes * MINUTE;
  withStore(device.store, (store) => {
    store
      .prepare("UPDATE meta SET value = ? WHERE key = 'read_only_read_at'")
      .run(String(at));
  });
}

async function followedBy(
  label: string,
  items: WireItemOptions[],
  ...events: Responder[]
): Promise<Harness> {
  const started = await startHarness(label);
  scriptHydration(started.server, {
    head: "1",
    items: { "core.note": items.map((item) => ({ item })) },
  });
  started.server.copyAnswer("GET", "/events", ...events);
  const hydrated = await started.device.hydrate(["core.note"], "library");
  if (!hydrated.ok) {
    await started.stop();
    throw new Error(JSON.stringify(hydrated.refusal));
  }
  return started;
}

function readAnswers(
  server: Harness["server"],
  ...rows: Array<Record<string, unknown>>
): void {
  server.answer("POST", "/items/bulk-get", () =>
    bulkGetOf(
      rows.map((row) => certifiedRead(answers.updated(row), BUILT_FOR)),
      { withReach: true, hidden: false },
    ),
  );
}

function looks(server: Harness["server"]): string[][] {
  return server.requests
    .filter(
      (request) =>
        request.method === "POST" && request.pathname === "/items/bulk-get",
    )
    .map((request) => (JSON.parse(request.body) as { ids: string[] }).ids);
}

async function readOnlyOf(
  device: Harness["device"],
  id: string,
): Promise<boolean> {
  const row = await device.get(id);
  if (!row.ok) throw new Error(JSON.stringify(row.refusal));
  return row.value.read_only;
}

describe("an item's read_only in a working copy", () => {
  it("takes read_only from a hydration and from a later frame", async () => {
    harness = await followedBy(
      "read-only-frames",
      [
        { id: "held", ...NOTE, read_only: true },
        { id: "open", ...NOTE, read_only: false },
      ],
      copyReplay("3", [
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({ id: "held", ...NOTE, version: 2, read_only: false }),
        ),
        copyItemEvent(
          "3",
          "item.updated",
          wireItem({ id: "open", ...NOTE, version: 2, read_only: true }),
        ),
      ]),
    );
    const { device } = harness;
    expect(await readOnlyOf(device, "held")).toBe(true);
    expect(await readOnlyOf(device, "open")).toBe(false);

    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect(await readOnlyOf(device, "held")).toBe(false);
    expect(await readOnlyOf(device, "open")).toBe(true);
  });

  it("answers false for an item whose answer leaves read_only out", async () => {
    harness = await hydratedHarness("read-only-left-out", {
      items: {
        "core.note": [
          { item: { id: "older", read_only: null } },
          // The witness: an item the same hydration took true, so a false on the
          // other item is the field's absence and not a copy that holds nothing.
          { item: { id: "newer", read_only: true } },
        ],
      },
    });
    expect(await readOnlyOf(harness.device, "older")).toBe(false);
    expect(await readOnlyOf(harness.device, "newer")).toBe(true);
  });

  it("answers false for an item saved here until the server answers", async () => {
    harness = await hydratedHarness("read-only-saved-here", {
      items: { "core.note": [{ item: { id: "n1", read_only: true } }] },
    });
    const { server, device } = harness;
    const made = await device.create({
      type: "core.note",
      properties: { title: "Made here", body: "not sent" },
    });
    if (!made.ok) throw new Error(JSON.stringify(made.refusal));
    const id = String(made.value.item_id ?? made.value.to_id);
    expect(await readOnlyOf(device, id)).toBe(false);

    const answered = wireItem({ id, read_only: true });
    scriptWrites(server, {
      create: [answers.created(answered)],
      read: [answers.updated(answered)],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(await readOnlyOf(device, id)).toBe(true);
  });

  it("holds every item of a source and type to one item's answer, with no event", async () => {
    harness = await hydratedHarness("read-only-refresh", {
      items: {
        "core.note": [
          { item: { id: "n1", ...NOTE } },
          { item: { id: "n2", ...NOTE } },
          { item: { id: "n3", ...NOTE } },
          // The witness: an item of another source, which the answer leaves as it was.
          { item: { id: "mine", type: "core.note" } },
        ],
      },
    });
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(
      server,
      wireItem({ id: "n1", ...NOTE, read_only: true }),
      wireItem({ id: "mine", type: "core.note" }),
    );
    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);

    const asked = looks(server);
    expect(asked).toHaveLength(1);
    expect(
      asked[0],
      "a read asked for more than one item of a pair",
    ).toHaveLength(2);
    for (const id of ["n1", "n2", "n3"]) {
      const row = await device.get(id);
      expect(row.ok && row.value.read_only, id).toBe(true);
      expect(row.ok && row.value.version, id).toBe(1);
    }
    expect(await readOnlyOf(device, "mine")).toBe(false);
  });

  it("asks nothing within 15 minutes of its last read, and asks again after them", async () => {
    harness = await followedBy(
      "read-only-interval",
      [{ id: "n1", ...NOTE }],
      copyHeadRead("1"),
    );
    const { server, device } = harness;

    lastRead(device, 14);
    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(0);

    lastRead(device, 16);
    readAnswers(server, wireItem({ id: "n1", ...NOTE, read_only: true }));
    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(1);
    expect(await readOnlyOf(device, "n1")).toBe(true);

    // The read it just made is the one the next catch-up counts from.
    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(1);
  });

  it("holds items to the answer once a held stream reaches the head", async () => {
    harness = await followedBy(
      "read-only-follow",
      [
        { id: "n1", ...NOTE },
        { id: "n2", ...NOTE },
      ],
      copyHeldLog([]),
    );
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(server, wireItem({ id: "n1", ...NOTE, read_only: true }));

    const followed = await device.follow(2);
    if (!followed.ok) throw new Error(JSON.stringify(followed.refusal));
    expect(await readOnlyOf(device, "n1")).toBe(true);
    expect(await readOnlyOf(device, "n2")).toBe(true);
    const told = followed.value.changes.filter(
      (change) => change.event === "item.updated",
    );
    expect(told).toHaveLength(1);
    expect(told[0]?.item_id).toBeNull();
    expect(followed.value.report.read_only_held).toBe(2);
    expect(followed.value.report.applied).toBe(0);
  });

  it("finishes a stream whose read of read_only fails, keeping what it holds", async () => {
    harness = await followedBy(
      "read-only-no-answer-follow",
      [{ id: "n1", ...NOTE, read_only: true }],
      copyHeldLog([
        copyItemEvent(
          "2",
          "item.created",
          wireItem({ id: "n2", ...NOTE, read_only: true }),
        ),
      ]),
    );
    const { server, device } = harness;
    lastRead(device, 16);
    server.answer("POST", "/items/bulk-get", {
      kind: "json",
      status: 500,
      body: { error: { code: "internal", message: "no" } },
    });

    const followed = await device.follow(2);

    expect(followed.ok, JSON.stringify(followed)).toBe(true);
    expect(looks(server)).toHaveLength(1);
    // The witness that the stream itself finished: its event landed.
    expect(followed.ok && followed.value.report.applied).toBe(1);
    expect(followed.ok && followed.value.report.read_only_held).toBe(0);
    expect(await readOnlyOf(device, "n2")).toBe(true);
    expect(await readOnlyOf(device, "n1")).toBe(true);
  });

  it("reports the items it held apart from the events it applied", async () => {
    harness = await followedBy(
      "read-only-report",
      [
        { id: "n1", ...NOTE },
        { id: "n2", ...NOTE },
      ],
      copyReplay("2", [
        copyItemEvent("2", "item.created", wireItem({ id: "n3", ...NOTE })),
      ]),
    );
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(server, wireItem({ id: "n1", ...NOTE, read_only: true }));

    const caught = await device.catchUp();

    if (!caught.ok) throw new Error(JSON.stringify(caught.refusal));
    expect(caught.value.applied).toBe(1);
    expect(caught.value.read_only_held).toBe(3);
  });

  it("reads another item of a source and type whose item the server leaves out", async () => {
    harness = await hydratedHarness("read-only-omitted", {
      items: {
        "core.note": [
          { item: { id: "n1", ...NOTE } },
          { item: { id: "n2", ...NOTE } },
        ],
      },
    });
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(server);
    readAnswers(server, wireItem({ id: "n2", ...NOTE, read_only: true }));

    expect((await device.catchUp()).ok).toBe(true);

    const asked = looks(server).flat();
    expect(asked).toHaveLength(2);
    expect(new Set(asked).size, "the same item was read twice").toBe(2);
    expect(await readOnlyOf(device, "n1")).toBe(true);
    expect(await readOnlyOf(device, "n2")).toBe(true);
  });

  it("stops at three items of a source and type the server keeps leaving out", async () => {
    harness = await hydratedHarness("read-only-omitted-stops", {
      items: {
        "core.note": ["n1", "n2", "n3", "n4", "n5"].map((id) => ({
          item: { id, ...NOTE, read_only: true },
        })),
      },
    });
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(server);
    readAnswers(server);
    readAnswers(server);

    expect((await device.catchUp()).ok).toBe(true);

    expect(looks(server)).toHaveLength(3);
    expect(await readOnlyOf(device, "n1")).toBe(true);

    // A source and type that cannot be answered leaves no read owed at once.
    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(3);
  });

  it("reads no item a write is waiting on", async () => {
    harness = await hydratedHarness("read-only-waiting-row", {
      items: {
        "core.note": [
          { item: { id: "n1", ...NOTE } },
          { item: { id: "n2", ...NOTE } },
        ],
      },
    });
    const { server, device } = harness;
    const edit = await device.update("n1", {
      properties: { title: "unsent", body: "unsent" },
      version: 1,
    });
    if (!edit.ok) throw new Error(JSON.stringify(edit.refusal));
    lastRead(device, 16);
    readAnswers(server, wireItem({ id: "n2", ...NOTE, read_only: true }));

    expect((await device.catchUp()).ok).toBe(true);

    expect(looks(server)).toEqual([["n2"]]);
    expect(await readOnlyOf(device, "n1")).toBe(true);
    expect(await readOnlyOf(device, "n2")).toBe(true);
  });

  it("keeps an edit waiting on an item whose read_only moves", async () => {
    harness = await hydratedHarness("read-only-under-edit", {
      items: {
        "core.note": [
          { item: { id: "n1", ...NOTE } },
          { item: { id: "n2", ...NOTE } },
        ],
      },
    });
    const { server, device } = harness;
    const edit = await device.update("n1", {
      properties: { title: "unsent", body: "unsent" },
      version: 1,
    });
    if (!edit.ok) throw new Error(JSON.stringify(edit.refusal));
    lastRead(device, 16);
    readAnswers(server, wireItem({ id: "n2", ...NOTE, read_only: true }));
    expect((await device.catchUp()).ok).toBe(true);

    const row = await device.get("n1");
    expect(row.ok && row.value.read_only).toBe(true);
    expect(row.ok && row.value.properties.title).toBe("unsent");
    const queue = await device.queue();
    expect(queue.ok && queue.value.map((write) => write.id)).toEqual([
      edit.value.id,
    ]);
  });

  it("finishes a catch-up whose read of read_only fails, keeping what it holds and asking again", async () => {
    harness = await followedBy(
      "read-only-no-answer",
      [{ id: "n1", ...NOTE, read_only: true }],
      copyReplay("2", [
        copyItemEvent(
          "2",
          "item.created",
          wireItem({ id: "n2", ...NOTE, read_only: true }),
        ),
      ]),
      copyHeadRead("2"),
    );
    const { server, device } = harness;
    lastRead(device, 16);
    server.answer("POST", "/items/bulk-get", {
      kind: "json",
      status: 500,
      body: { error: { code: "internal", message: "no" } },
    });
    readAnswers(server, wireItem({ id: "n1", ...NOTE, read_only: false }));
    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    // The witness that the sync itself finished: its event landed and its
    // cursor moved.
    expect(caught.ok && caught.value.cursor).toBe("2");
    expect(await readOnlyOf(device, "n2")).toBe(true);
    expect(await readOnlyOf(device, "n1")).toBe(true);

    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(2);
    expect(await readOnlyOf(device, "n1")).toBe(false);
  });

  it("sends an edit of a read-only item, and holds the answer's read_only", async () => {
    harness = await hydratedHarness("read-only-edit", {
      items: {
        "core.note": [{ item: { id: "n1", ...NOTE, read_only: true } }],
      },
    });
    const { server, device } = harness;
    const edit = await device.update("n1", {
      properties: { title: "edited", body: "edited" },
      version: 1,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);

    const answered = wireItem({
      id: "n1",
      ...NOTE,
      version: 2,
      properties: { title: "edited", body: "edited" },
      read_only: true,
    });
    scriptWrites(server, {
      update: [answers.updated(answered)],
      read: [answers.updated(answered)],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(drained.ok && drained.value.verdicts.map((v) => v.verdict)).toEqual([
      "accepted",
    ]);
    expect(
      server.requests.some(
        (request) =>
          request.method === "PATCH" && request.pathname.includes("n1"),
      ),
      "the edit of a read-only item never reached the server",
    ).toBe(true);
    const row = await device.get("n1");
    expect(row.ok && row.value.properties.title).toBe("edited");
    expect(row.ok && row.value.read_only).toBe(true);
  });

  it("answers read_only to a binding as the server gave it", async () => {
    bound = await bindingHarness("read-only-binding", {
      items: {
        "core.note": [
          { item: { id: "held", read_only: true } },
          { item: { id: "open", read_only: false } },
        ],
      },
    });
    const held = await bound.device.get("held");
    expect(held.ok && held.value?.readOnly).toBe(true);
    const open = await bound.device.get("open");
    expect(open.ok && open.value?.readOnly).toBe(false);
  });

  it("answers an item's read_only_reason to a binding as the server gave it", async () => {
    bound = await bindingHarness("read-only-reason-binding", {
      items: {
        "core.note": [
          { item: { id: "marked", read_only: true, read_only_reason: REASON } },
          { item: { id: "open", read_only: false } },
        ],
      },
    });
    const marked = await bound.device.get("marked");
    expect(marked.ok && marked.value?.readOnly).toBe(true);
    expect(marked.ok && marked.value?.readOnlyReason).toBe(REASON);
    const open = await bound.device.get("open");
    expect(open.ok && (open.value?.readOnlyReason ?? null)).toBeNull();
  });
});

const REASON = "Synced from the calendar";
const ACTIVE = "2026-09-18T12:00:00.000Z";

async function markOf(
  device: Harness["device"],
  id: string,
): Promise<[boolean, string | null]> {
  const row = await device.get(id);
  if (!row.ok) throw new Error(JSON.stringify(row.refusal));
  return [row.value.read_only, row.value.read_only_reason ?? null];
}

describe("an item's own read-only mark in a working copy", () => {
  it("takes an item's read_only_reason from a hydration and from a later frame", async () => {
    harness = await followedBy(
      "read-only-reason-frames",
      [{ id: "marked", ...NOTE, read_only: true, read_only_reason: REASON }],
      copyReplay("3", [
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({ id: "marked", ...NOTE, version: 2, read_only: false }),
        ),
        copyItemEvent(
          "3",
          "item.updated",
          wireItem({
            id: "marked",
            ...NOTE,
            version: 3,
            read_only: false,
            read_only_reason: REASON,
          }),
        ),
      ]),
    );
    const { device } = harness;
    expect(await markOf(device, "marked")).toEqual([true, REASON]);

    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect(await markOf(device, "marked")).toEqual([false, REASON]);
  });

  it("reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force", async () => {
    harness = await hydratedHarness("read-only-reason-hold", {
      items: {
        "core.note": [
          {
            item: {
              id: "m1",
              ...NOTE,
              read_only: true,
              read_only_reason: REASON,
            },
          },
          {
            item: {
              id: "m2",
              ...NOTE,
              read_only: true,
              read_only_reason: REASON,
            },
          },
          { item: { id: "n1", ...NOTE, read_only: true } },
          { item: { id: "n2", ...NOTE, read_only: true } },
        ],
      },
    });
    const { server, device } = harness;
    lastRead(device, 16);
    readAnswers(
      server,
      wireItem({ id: "n1", ...NOTE, read_only: false }),
      wireItem({
        id: "m1",
        ...NOTE,
        read_only: true,
        read_only_reason: REASON,
      }),
    );

    const caught = await device.catchUp();
    if (!caught.ok) throw new Error(JSON.stringify(caught.refusal));

    const asked = looks(server);
    expect(asked).toHaveLength(1);
    expect(
      asked[0]?.filter((id) => id.startsWith("m")),
      "the look did not read one marked item",
    ).toHaveLength(1);
    expect(asked[0]?.filter((id) => id.startsWith("n"))).toHaveLength(1);
    // The witness that the hold reached the source and type: both unmarked items moved.
    expect(await readOnlyOf(device, "n1")).toBe(false);
    expect(await readOnlyOf(device, "n2")).toBe(false);
    expect(await markOf(device, "m1")).toEqual([true, REASON]);
    expect(await markOf(device, "m2")).toEqual([true, REASON]);
    expect(
      caught.value.read_only_held,
      "an item whose read_only stayed was counted",
    ).toBe(2);
  });

  it("drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true", async () => {
    harness = await hydratedHarness("read-only-reason-dropped", {
      items: {
        "core.note": [
          {
            item: {
              id: "m1",
              ...NOTE,
              read_only: true,
              read_only_reason: REASON,
            },
          },
          {
            item: {
              id: "m2",
              ...NOTE,
              read_only: true,
              read_only_reason: REASON,
            },
          },
        ],
      },
    });
    const { server, device } = harness;
    let inForce = true;
    server.answer("POST", "/items/bulk-get", () =>
      bulkGetOf(
        [
          certifiedRead(
            answers.updated(
              wireItem({
                id: "m1",
                ...NOTE,
                read_only: inForce,
                read_only_reason: REASON,
              }),
            ),
            BUILT_FOR,
          ),
        ],
        { withReach: true, hidden: false },
      ),
    );
    const look = async (): Promise<number> => {
      lastRead(device, 16);
      const caught = await device.catchUp();
      if (!caught.ok) throw new Error(JSON.stringify(caught.refusal));
      return caught.value.read_only_held;
    };

    // The witness: a source and type whose every item holds a mark is read, and a mark in force stays.
    expect(await look()).toBe(0);
    expect(looks(server)).toHaveLength(1);
    expect(await markOf(device, "m2")).toEqual([true, REASON]);

    inForce = false;
    expect(await look()).toBe(2);
    expect(await markOf(device, "m1")).toEqual([false, REASON]);
    expect(await markOf(device, "m2")).toEqual([false, REASON]);

    inForce = true;
    expect(await look()).toBe(2);
    expect(await markOf(device, "m1")).toEqual([true, REASON]);
    expect(await markOf(device, "m2")).toEqual([true, REASON]);
    expect(looks(server)).toHaveLength(3);
  });

  it("holds an item's last_activity_at as the server gave it through a change to its read_only_reason alone", async () => {
    harness = await followedBy(
      "read-only-reason-activity",
      [
        {
          id: "marked",
          ...NOTE,
          updated_at: "2026-09-19T00:00:00.000Z",
          last_activity_at: ACTIVE,
        },
      ],
      copyReplay("2", [
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({
            id: "marked",
            ...NOTE,
            version: 2,
            updated_at: "2026-09-20T00:00:00.000Z",
            last_activity_at: ACTIVE,
            read_only: true,
            read_only_reason: REASON,
          }),
        ),
      ]),
    );
    const { device } = harness;
    const activity = async (): Promise<string> => {
      const row = await device.get("marked");
      if (!row.ok) throw new Error(JSON.stringify(row.refusal));
      return row.value.last_activity_at;
    };
    expect(await activity(), "an item new to the copy").toBe(ACTIVE);

    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect(await markOf(device, "marked")).toEqual([true, REASON]);
    expect(await activity(), "an item at a later version").toBe(ACTIVE);
  });

  it("reads the next item of a source and type whose read answers an item with its read_only_reason, and marks no other item", async () => {
    harness = await hydratedHarness("read-only-reason-omitted", {
      items: {
        "core.note": [
          { item: { id: "n1", ...NOTE } },
          { item: { id: "n2", ...NOTE } },
          { item: { id: "n3", ...NOTE } },
        ],
      },
    });
    const { server, device } = harness;
    // One responder reads its answers in turn: a scripted door repeats its last answer.
    const reads = [
      wireItem({
        id: "n1",
        ...NOTE,
        read_only: true,
        read_only_reason: REASON,
      }),
      wireItem({ id: "n2", ...NOTE, read_only: false }),
      wireItem({ id: "n1", ...NOTE, read_only: true }),
    ];
    server.answer("POST", "/items/bulk-get", () =>
      bulkGetOf(
        [certifiedRead(answers.updated(reads.shift() ?? {}), BUILT_FOR)],
        {
          withReach: true,
          hidden: false,
        },
      ),
    );
    lastRead(device, 16);

    expect((await device.catchUp()).ok).toBe(true);

    const asked = looks(server).flat();
    expect(asked).toHaveLength(2);
    expect(new Set(asked).size, "the same item was read twice").toBe(2);
    for (const id of ["n2", "n3"]) {
      expect(await readOnlyOf(device, id), id).toBe(false);
    }

    // The witness: the same answer without a reason holds the source and type to it.
    lastRead(device, 16);
    expect((await device.catchUp()).ok).toBe(true);
    expect(looks(server)).toHaveLength(3);
    for (const id of ["n2", "n3"]) {
      expect(await readOnlyOf(device, id), id).toBe(true);
    }
  });
});
