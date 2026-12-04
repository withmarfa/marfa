import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  BindingDevice,
  BindingTrashPreview,
  Call,
} from "../../device/binding-adapter.js";
import {
  SCRIPTED_INSTANCE,
  answers,
  copyItemEvent,
  copyReplay,
  refusal,
  wireItem,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import type { Outcome, Refusal } from "../../device/protocol.js";
import {
  BUILT_FOR,
  type Answer,
  type ScriptedServer,
} from "../../device/scripted-server.js";
import { quietly } from "./binding.shared.js";
import {
  scriptHydration,
  startBindingHarness,
  type BindingHarness,
} from "./harness.js";

const NAMED = "01900000-0000-7000-8000-0000000000a1";
const TAKEN = "01900000-0000-7000-8000-0000000000a2";
const OTHER = "01900000-0000-7000-8000-0000000000a3";
const BINNED = "01900000-0000-7000-8000-0000000000a4";
const CHILD = "01900000-0000-7000-8000-0000000000a5";
const EDGE = "01900000-0000-7000-8000-0000000000e1";
const SOURCE = "fixture-source";

const KEY_OF: Record<string, string> = {
  [NAMED]: "key-named",
  [TAKEN]: "key-taken",
  [BINNED]: "key-binned",
};

function row(id: string, extra: Partial<WireItemOptions> = {}) {
  return {
    item: {
      id,
      ...(KEY_OF[id] === undefined
        ? {}
        : { source: SOURCE, source_id: KEY_OF[id] }),
      ...extra,
    },
  };
}

interface Copy extends BindingHarness {
  script: {
    preview: Answer;
    trash: Answer;
    purge: Answer;
    log: Answer;
  };
  instance: (id: string) => void;
}

let harness: Copy | undefined;
const gates: Array<() => void> = [];

afterEach(async () => {
  for (const open of gates.splice(0)) open();
  await harness?.stop();
  harness = undefined;
});

function gated(then: Answer): { answer: Answer; open: () => void } {
  let open!: () => void;
  const until = new Promise<void>((resolve) => {
    open = resolve;
  });
  gates.push(open);
  return { answer: { kind: "gated", until, then }, open };
}

function previewOf(
  named: string[],
  taken: string[] = [],
  truncated = false,
): BindingTrashPreview {
  const entry = (id: string) => ({ id, type: "core.note", version: 1 });
  return {
    items: named.map((id, index) => ({
      ...entry(id),
      takes: index === 0 ? taken.map(entry) : [],
      count: index === 0 ? taken.length + 1 : 1,
      truncated: index === 0 && truncated,
    })),
    count: named.length + taken.length,
    digest: "d".repeat(64),
  };
}

function previewAnswer(preview: BindingTrashPreview): Answer {
  return {
    kind: "json",
    status: 200,
    body: {
      ...preview,
      items: preview.items.map(({ truncated, ...item }) => ({
        ...item,
        ...(truncated ? { truncated } : {}),
      })),
    },
  };
}

const OK: Answer = { kind: "json", status: 200, body: { ok: true } };
const PLAN_CHANGED = refusal(
  409,
  "trash_plan_changed",
  "What the trash would take has changed",
);

function trashedLog(...ids: string[]): Answer {
  const head = String(10 + ids.length);
  return copyReplay(
    head,
    ids.map((id, index) =>
      copyItemEvent(
        String(11 + index),
        "item.trashed",
        wireItem({
          ...row(id).item,
          state: "trashed",
          version: 2,
          updated_at: "2026-10-01T00:00:00.000Z",
          trashed_at: "2026-10-01T00:00:00.000Z",
        }),
      ),
    ),
  );
}

async function copy(label: string): Promise<Copy> {
  const started = await startBindingHarness(label);
  const script: Copy["script"] = {
    preview: previewAnswer(previewOf([NAMED], [TAKEN])),
    trash: OK,
    purge: OK,
    log: copyReplay("10", []),
  };
  let instance = SCRIPTED_INSTANCE;
  const { server, device } = started;
  harness = {
    ...started,
    script,
    instance: (id) => {
      instance = id;
    },
  };
  server.copyAnswer("GET", "/", () =>
    answers.root(Number(BUILT_FOR), instance),
  );
  scriptHydration(server, {
    head: "10",
    instance: () => instance,
    replay: () => script.log,
    items: {
      "core.note": [
        row(NAMED),
        row(TAKEN),
        row(OTHER),
        row(BINNED, { state: "trashed", version: 3 }),
        row(CHILD),
      ],
    },
    edges: {
      "parent-of": [{ id: EDGE, from_id: OTHER, to_id: CHILD }],
    },
  });
  server.answer("POST", "/items/trash-preview", () => script.preview);
  server.answer("POST", "/items/trash", () => script.trash);
  server.answer("POST", /^\/items\/[^/]+\/purge$/, () => script.purge);
  server.answer(
    "PATCH",
    /^\/(views|folders)\/[^/]+$/,
    refusal(404, "item_not_found", "Item not found"),
  );
  const hydrated = await device.call("hydrateWith", ["core.note"], "library", [
    "about",
    "parent-of",
  ]);
  expect(hydrated.ok, JSON.stringify(hydrated)).toBe(true);
  return harness;
}

function sent(server: ScriptedServer, pathname: string | RegExp): number {
  return server.requests.filter(
    (request) =>
      request.method !== "GET" &&
      (typeof pathname === "string"
        ? request.pathname === pathname
        : pathname.test(request.pathname)),
  ).length;
}

function logReads(server: ScriptedServer): number {
  return server.requests.filter((request) => request.pathname === "/events")
    .length;
}

async function value<T>(answer: PromiseLike<Outcome<T>>): Promise<T> {
  const outcome = await answer;
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function refused<T>(answer: PromiseLike<Outcome<T>>) {
  const outcome = await answer;
  expect(outcome.ok, "the call was taken").toBe(false);
  if (outcome.ok) throw new Error("the call was taken");
  return outcome.refusal;
}

function waitingIn(why: Refusal): Array<{ id: string; item: string }> {
  const { local } = JSON.parse(why.raw) as {
    local?: { code?: string; details?: { writes?: unknown } };
  };
  expect(local?.code, why.raw).toBe("writes_waiting");
  return (local?.details?.writes ?? []) as Array<{ id: string; item: string }>;
}

async function queued(device: BindingDevice) {
  return (await value(device.queue())).map((write) => ({
    id: write.id,
    verdict: write.verdict,
    body: write.body,
  }));
}

async function binned(device: BindingDevice): Promise<string[]> {
  const listed = await value(
    device.call<{ items: Array<{ id: string }> }>("list", {
      states: ["trashed"],
    }),
  );
  return listed.items
    .map((item) => item.id)
    .filter((id) => id !== BINNED)
    .sort();
}

const edit = (device: BindingDevice, id: string) =>
  device.updateItem(id, { properties: { title: "new" }, baseVersion: 1 });

const moveToStartFrom = (device: BindingDevice, id: string) =>
  device.call("updateEdge", EDGE, {
    properties: {},
    baseVersion: 1,
    moves: { end: "from", to: id },
  });

const keyed = (device: BindingDevice, id: string) =>
  device.createItem({
    type: "core.note",
    source: SOURCE,
    sourceId: KEY_OF[id]!,
    properties: { title: "keyed", body: "keyed" },
  });

const changeView = (device: BindingDevice, id: string) =>
  device.call("changeView", id, { title: "new" }, 1);

const changeFolder = (device: BindingDevice, id: string) =>
  device.changeFolder(id, { title: "new", query: { types: ["core.note"] } }, 1);

/** Every way a caller writes to `id` that a removal of it has to refuse. */
const WRITES = [
  ["an edit", edit],
  ["a tag", (d: BindingDevice, id: string) => d.addTag(id, "t")],
  ["a create under its natural key", keyed],
  ["an edge moved to start from it", moveToStartFrom],
  ["a change to it as a view", changeView],
  ["a change to it as a folder", changeFolder],
] as const;

/** Every way a caller writes to an item in the bin; the restore last, since
 *  it takes the item out. */
const BIN_WRITES = [
  ["a tag", (d: BindingDevice, id: string) => d.addTag(id, "t")],
  ["a create under its natural key", keyed],
  ["a change to it as a view", changeView],
  ["a change to it as a folder", changeFolder],
  ["a restore", (d: BindingDevice, id: string) => d.call("restoreItem", id)],
] as const;

/** Writes the copy refuses an item in the bin, whatever holds it. */
const NEVER_BIN_WRITES = [
  ["an edit", edit],
  [
    "an edge made from it",
    (d: BindingDevice, id: string) =>
      d.call("createEdge", { fromId: id, toId: OTHER, edgeType: "about" }),
  ],
  ["an edge moved to start from it", moveToStartFrom],
] as const;

async function expectBeingRemoved(
  answer: PromiseLike<Outcome<unknown>>,
  what: string,
  id?: string,
) {
  const outcome = await answer;
  expect(outcome.ok, `${what} was taken while the removal was out`).toBe(false);
  if (outcome.ok) return;
  expect(outcome.refusal.code, outcome.refusal.raw).toBe("validation");
  expect(outcome.refusal.local, outcome.refusal.raw).toBe("item_being_removed");
  if (id !== undefined) expect(outcome.refusal.raw).toContain(id);
}

/** The same writes, now that nothing holds `id`. */
async function expectTaken(
  device: BindingDevice,
  server: ScriptedServer,
  id: string,
  writes: typeof WRITES | typeof BIN_WRITES = WRITES,
) {
  const reached = () => sent(server, /^\/(views|folders)\//);
  const before = reached();
  for (const [what, write] of writes) {
    const outcome = await write(device, id);
    if (what.endsWith("a view") || what.endsWith("a folder")) {
      // Sent, and refused by the server's own answer.
      expect(outcome.ok ? null : outcome.refusal.server?.code, what).toBe(
        "item_not_found",
      );
    } else {
      expect(outcome.ok, `${what}: ${JSON.stringify(outcome)}`).toBe(true);
    }
  }
  expect(reached()).toBe(before + 2);
}

async function untilSent(
  server: ScriptedServer,
  pathname: string | RegExp,
  count = 1,
) {
  await vi.waitFor(
    () => {
      expect(sent(server, pathname)).toBe(count);
    },
    { timeout: 10_000, interval: 20 },
  );
}

describe("a preview of several items", () => {
  it("refuses to preview or trash no item or more than twenty, sending nothing", async () => {
    const { server, device } = await copy("trash-bounds");
    const ids = (count: number) =>
      Array.from(
        { length: count },
        (_, index) =>
          `01900000-0000-7000-8000-0000000001${String(index).padStart(2, "0")}`,
      );
    for (const named of [[], ids(21)]) {
      for (const call of [
        device.previewTrash(named),
        device.trashItems(previewOf(named)),
      ]) {
        const refusal = await refused<unknown>(call);
        expect(refusal.code, refusal.raw).toBe("validation");
        expect(refusal.local, refusal.raw).toBe("validation_error");
      }
    }
    expect(sent(server, /^\/items\/trash/)).toBe(0);

    // The witness: twenty distinct items, one named twice, are sent.
    await value(device.previewTrash([...ids(20), ids(1)[0]!]));
    await value(device.trashItems(previewOf(ids(20))));
    expect(sent(server, "/items/trash-preview")).toBe(1);
    expect(sent(server, "/items/trash")).toBe(1);
  });

  it("refuses a preview and a trash it cannot send, keeping the items and the queue", async () => {
    const { server, device } = await copy("trash-unsent");
    await value(edit(device, OTHER));
    const preview = await value(device.previewTrash([NAMED]));
    const before = await queued(device);

    await server.offline();
    for (const call of [
      device.previewTrash([NAMED]),
      device.trashItems(preview),
    ]) {
      const refusal = await refused<unknown>(call);
      expect(refusal.code, refusal.raw).toBe("network");
    }
    expect(await queued(device)).toEqual(before);
    expect(await binned(device)).toEqual([]);

    // The witness: with the server back, both calls go through.
    await server.online();
    await value(device.previewTrash([NAMED]));
    await value(device.trashItems(preview));
    expect(sent(server, "/items/trash")).toBe(1);
  });

  it.each(["preview", "trash"] as const)(
    "expires the copy and sends nothing further for a %s at another instance",
    async (asked) => {
      const { server, device, instance } = await copy(`trash-other-${asked}`);
      const preview = await value(device.previewTrash([NAMED]));
      expect((await value(device.status())).hydration).toBe("complete");
      const before = sent(server, /^\/items\/trash/);

      instance("01900000-0000-7000-8000-0000000000ff");
      const refusal = await refused<unknown>(
        asked === "preview"
          ? device.previewTrash([NAMED])
          : device.trashItems(preview),
      );
      expect(refusal.code, refusal.raw).toBe("copy_expired");
      expect((await value(device.status())).hydration).toBe("expired");
      expect(sent(server, /^\/items\/trash/)).toBe(before);
    },
  );
});

describe("a trash of several items", () => {
  it("returns only once the copy has taken the server's events through the trash, and answers settled", async () => {
    const { server, device, script } = await copy("trash-settled");
    const preview = await value(device.previewTrash([NAMED]));
    const log = gated(trashedLog(TAKEN, NAMED));
    script.log = log.answer;
    const before = logReads(server);

    const trash = device.trashItems(preview);
    await vi.waitFor(
      () => {
        expect(logReads(server)).toBeGreaterThan(before);
      },
      { timeout: 10_000, interval: 20 },
    );
    await quietly();
    expect(trash.settled, "it returned with the log unread").toBe(false);
    log.open();

    expect(await value(trash)).toEqual({ settled: true });
    expect(await binned(device)).toEqual([NAMED, TAKEN]);
    const posted = server.requests.filter(
      (request) => request.pathname === "/items/trash",
    );
    expect(
      posted.map((request) => JSON.parse(request.body) as unknown),
    ).toEqual([{ ids: [NAMED], digest: preview.digest }]);
    expect(await value(device.queue())).toEqual([]);
  });

  // No retry: its claim is an elapsed-time bound.
  it(
    "returns no sooner than five seconds where the log does not answer, saying why the copy is behind",
    { retry: 0, timeout: 30_000 },
    async () => {
      const { device, script } = await copy("trash-stalled");
      const preview = await value(device.previewTrash([NAMED]));
      script.log = { kind: "stall" };
      const started = performance.now();
      const report = await value(device.trashItems(preview));
      // The server's answer comes after the call starts, so this is the least.
      expect(performance.now() - started).toBeGreaterThanOrEqual(5_000);
      expect(report.settled).toBe(false);
      expect(report.behind).toEqual(expect.stringContaining("log"));
      expect(await binned(device)).toEqual([]);
    },
  );

  it("answers not settled, saying why, where the log cannot be read", async () => {
    const { device, script } = await copy("trash-unread");
    const preview = await value(device.previewTrash([NAMED]));
    script.log = refusal(500, "internal_error", "The log cannot be read");
    const report = await value(device.trashItems(preview));
    expect(report.settled).toBe(false);
    expect(report.behind).toEqual(expect.stringContaining("log"));
    expect(await binned(device)).toEqual([]);
  });

  const REFUSALS: Array<[string, Answer, number]> = [
    ["trash_plan_changed", PLAN_CHANGED, 409],
    ["forbidden", refusal(403, "forbidden", "Not yours to trash"), 403],
  ];
  it.each(REFUSALS)(
    "passes on a %s refusal, keeping the items and the queue",
    async (code, answer, status) => {
      const { server, device, script } = await copy(`trash-refused-${code}`);
      await value(edit(device, OTHER));
      const preview = await value(device.previewTrash([NAMED]));
      const before = await queued(device);
      script.trash = answer;

      const refusal = await refused(device.trashItems(preview));
      expect(refusal.server?.code, refusal.raw).toBe(code);
      expect(refusal.server?.status).toBe(status);
      expect(sent(server, "/items/trash")).toBe(1);
      expect(await queued(device)).toEqual(before);
      expect(await binned(device)).toEqual([]);
    },
  );

  it("refuses network where a sent trash is never answered, leaving the copy as it was", async () => {
    const { server, device, script } = await copy("trash-unanswered");
    await value(edit(device, OTHER));
    const preview = await value(device.previewTrash([NAMED]));
    const before = await queued(device);
    script.trash = { kind: "drop" };

    const refusal = await refused(device.trashItems(preview));
    expect(refusal.code, refusal.raw).toBe("network");
    expect(sent(server, "/items/trash")).toBeGreaterThanOrEqual(1);
    expect(await queued(device)).toEqual(before);
    expect(await binned(device)).toEqual([]);
  });
});

type Waiting = "unanswered" | "blocked" | "dead";

async function settleAs(
  { server, device }: Copy,
  state: Waiting,
  method: "PATCH" | "POST",
  door: string,
): Promise<void> {
  if (state === "unanswered") return;
  server.answer(
    method,
    door,
    state === "blocked"
      ? refusal(401, "unauthorized", "Refused")
      : refusal(409, "idempotency_key_in_flight", "In flight"),
  );
  if (state === "blocked") {
    await value(device.drain());
    return;
  }
  // A key reported in flight counts only once the server's claim on it has
  // lapsed. The first drain starts the count; the store's clock is then put
  // seven minutes on, so each of the five drains after it counts, and the fifth
  // is the end.
  await value(device.drain());
  await device.fault("clock-offset=420000");
  try {
    for (let pass = 0; pass < 5; pass += 1) await value(device.drain());
  } finally {
    await device.fault(null);
  }
}

const verdicts = async (device: BindingDevice) =>
  (await queued(device)).map((write) => write.verdict?.verdict ?? "unanswered");

async function waitingCreate(
  started: Copy,
  id: string,
  source: string | undefined,
  state: Waiting,
) {
  const { server, device } = started;
  server.answer("POST", "/items/lookup", answers.lookup([]));
  const create = await value(
    device.createItem({
      type: "core.note",
      source,
      sourceId: KEY_OF[id]!,
      properties: { title: "keyed", body: "keyed" },
    }),
  );
  await settleAs(started, state, "POST", "/items");
  expect(await verdicts(device)).toEqual([state]);
  return create;
}

describe("a trash while writes wait", () => {
  type Arrange = (copy: Copy) => Promise<void>;
  const editLeft =
    (state: Waiting): Arrange =>
    async (started) => {
      await value(edit(started.device, NAMED));
      await settleAs(started, state, "PATCH", `/items/${NAMED}`);
    };

  const HELD_UP: Array<[string, string | undefined, Arrange, string]> = [
    [
      "an unanswered write to a named item",
      undefined,
      async ({ device }) => void (await value(edit(device, NAMED))),
      NAMED,
    ],
    [
      "an unanswered write to a taken item",
      undefined,
      async ({ device }) => void (await value(device.addTag(TAKEN, "t"))),
      TAKEN,
    ],
    [
      "an edge move to start from a named item",
      undefined,
      async ({ device }) => void (await value(moveToStartFrom(device, NAMED))),
      NAMED,
    ],
    ["a blocked write", "blocked", editLeft("blocked"), NAMED],
    ["a dead write", "dead", editLeft("dead"), NAMED],
  ];
  it.each(HELD_UP)(
    "refuses a trash over %s, sending nothing and keeping the queue",
    async (_what, verdict, arrange, item) => {
      const held = await copy("trash-waiting");
      const { server, device, script } = held;
      const preview = await value(device.previewTrash([NAMED]));
      // The witness: with nothing waiting, this trash is sent.
      script.trash = PLAN_CHANGED;
      await refused(device.trashItems(preview));
      expect(sent(server, "/items/trash")).toBe(1);

      await arrange(held);
      const before = await queued(device);
      expect(before.map((write) => write.verdict?.verdict)).toEqual([verdict]);

      const why = await refused(device.trashItems(preview));
      expect(why.code, why.raw).toBe("validation");
      expect(waitingIn(why)).toEqual([{ id: before[0]!.id, item }]);
      expect(sent(server, "/items/trash")).toBe(1);
      expect(await queued(device)).toEqual(before);
    },
  );

  const CREATES: Array<[string, string, string | undefined, Waiting]> = [
    ["a named item, naming its source", NAMED, SOURCE, "unanswered"],
    ["a named item, naming no source", NAMED, undefined, "unanswered"],
    ["a taken item, naming its source", TAKEN, SOURCE, "unanswered"],
    ["a taken item, naming no source", TAKEN, undefined, "unanswered"],
    ["a named item, once blocked", NAMED, SOURCE, "blocked"],
    ["a named item, once dead", NAMED, SOURCE, "dead"],
  ];
  it.each(CREATES)(
    "refuses a trash over a waiting create under the natural key of %s",
    async (_what, id, source, state) => {
      const started = await copy("trash-create");
      const { server, device, script } = started;
      const preview = await value(device.previewTrash([NAMED]));
      // The witness: with nothing waiting, this trash is sent.
      script.trash = PLAN_CHANGED;
      await refused(device.trashItems(preview));
      expect(sent(server, "/items/trash")).toBe(1);

      const create = await waitingCreate(started, id, source, state);
      const before = await queued(device);
      const why = await refused(device.trashItems(preview));
      expect(why.code, why.raw).toBe("validation");
      expect(waitingIn(why)).toEqual([{ id: create.id, item: id }]);
      expect(sent(server, "/items/trash")).toBe(1);
      expect(await queued(device)).toEqual(before);
    },
  );

  const STATES: Waiting[] = ["unanswered", "blocked", "dead"];
  it.each(STATES)(
    "refuses a trash whose preview cut what it takes over another item's %s write",
    async (state) => {
      const started = await copy("trash-waiting-cut");
      const { server, device, script } = started;
      script.trash = PLAN_CHANGED;
      const write = await value(edit(device, OTHER));
      await settleAs(started, state, "PATCH", `/items/${OTHER}`);
      expect(await verdicts(device)).toEqual([state]);
      // A create waits too: its item is the new id it carries, which no
      // listing names, so only a cut preview reaches it.
      const create = await value(
        device.createItem({
          type: "core.note",
          properties: { title: "new", body: "new" },
        }),
      );
      expect(create.itemId, "the create carries no item id").toBeDefined();
      // The witness: a preview that lists all it takes leaves these writes be.
      await refused(device.trashItems(previewOf([NAMED], [TAKEN])));
      expect(sent(server, "/items/trash")).toBe(1);
      const before = await queued(device);

      const why = await refused(
        device.trashItems(previewOf([NAMED], [TAKEN], true)),
      );
      expect(why.code, why.raw).toBe("validation");
      expect(
        [...waitingIn(why)].sort((a, b) => a.item.localeCompare(b.item)),
        "the refusal left out a waiting write or named the wrong item for the create",
      ).toEqual(
        [
          { id: write.id, item: OTHER },
          { id: create.id, item: create.itemId! },
        ].sort((a, b) => a.item.localeCompare(b.item)),
      );
      expect(sent(server, "/items/trash")).toBe(1);
      expect(await queued(device)).toEqual(before);
    },
  );

  it("lists a waiting edit and a waiting create under a listed item's natural key, each with its item", async () => {
    const started = await copy("trash-waiting-both");
    const { server, device, script } = started;
    const preview = await value(device.previewTrash([NAMED]));
    script.trash = PLAN_CHANGED;
    await refused(device.trashItems(preview));
    expect(sent(server, "/items/trash")).toBe(1);

    const create = await waitingCreate(started, NAMED, SOURCE, "unanswered");
    const changed = await value(edit(device, TAKEN));
    const why = await refused(device.trashItems(preview));
    expect(why.code, why.raw).toBe("validation");
    expect(
      [...waitingIn(why)].sort((a, b) => a.item.localeCompare(b.item)),
      "the refusal left out a waiting write or named the wrong item",
    ).toEqual(
      [
        { id: create.id, item: NAMED },
        { id: changed.id, item: TAKEN },
      ].sort((a, b) => a.item.localeCompare(b.item)),
    );
    expect(sent(server, "/items/trash")).toBe(1);
  });
});

describe("a purge while a create under the item's natural key waits", () => {
  const PURGE_CREATES: Array<[string, string | undefined, Waiting]> = [
    ["unanswered, naming the item's source", SOURCE, "unanswered"],
    ["unanswered, naming no source", undefined, "unanswered"],
    ["blocked", SOURCE, "blocked"],
    ["dead", SOURCE, "dead"],
  ];
  it.each(PURGE_CREATES)(
    "refuses a purge over a create under the item's natural key that is %s",
    async (_how, source, state) => {
      const started = await copy("purge-waiting-create");
      const { server, device, script } = started;
      // The witness: with nothing waiting, this purge is sent.
      script.purge = refusal(409, "version_conflict", "The item moved");
      await refused(device.purgeItem(BINNED));
      const purges = () => sent(server, `/items/${BINNED}/purge`);
      expect(purges()).toBe(1);

      const create = await waitingCreate(started, BINNED, source, state);
      const before = await queued(device);
      const why = await refused(device.purgeItem(BINNED));
      expect(why.code, why.raw).toBe("invalid");
      expect(why.raw).toContain(create.id);
      expect(purges()).toBe(1);
      expect(await queued(device)).toEqual(before);
    },
  );
});

async function held(
  { server, device, script }: Copy,
  removal: "trash" | "purge",
  preview: BindingTrashPreview = previewOf([NAMED], [TAKEN]),
  purged: string = BINNED,
): Promise<{ call: Call<unknown>; release: () => Promise<void> }> {
  const answer = gated(
    removal === "trash"
      ? PLAN_CHANGED
      : refusal(409, "version_conflict", "The item moved"),
  );
  script[removal] = answer.answer;
  const call =
    removal === "trash" ? device.trashItems(preview) : device.purgeItem(purged);
  await untilSent(
    server,
    removal === "trash" ? "/items/trash" : `/items/${purged}/purge`,
  );
  return {
    call,
    release: async () => {
      expect(call.settled, "the removal returned before its answer").toBe(
        false,
      );
      answer.open();
      await refused(call);
      script[removal] = OK;
    },
  };
}

describe("a removal holds its items until it returns", () => {
  it("refuses every write to an item a trash names or takes, until the trash returns", async () => {
    const started = await copy("trash-holds");
    const { server, device } = started;
    const trash = await held(started, "trash");

    for (const id of [NAMED, TAKEN]) {
      for (const [what, write] of WRITES) {
        await expectBeingRemoved(write(device, id), what, id);
      }
    }
    expect(await value(device.queue())).toEqual([]);
    expect(sent(server, /^\/(views|folders)\//)).toBe(0);
    // The witness: an item the trash leaves is written to meanwhile.
    await value(edit(device, OTHER));

    await trash.release();
    await expectTaken(device, server, NAMED);
    await value(edit(device, TAKEN));
    await value(keyed(device, TAKEN));
  });

  it("refuses every write to an item a purge has out, until the purge returns", async () => {
    const started = await copy("purge-holds");
    const { server, device } = started;
    const purge = await held(started, "purge");

    for (const [what, write] of [...NEVER_BIN_WRITES, ...BIN_WRITES]) {
      await expectBeingRemoved(write(device, BINNED), what, BINNED);
    }
    expect(await value(device.queue())).toEqual([]);
    expect(sent(server, /^\/(views|folders)\//)).toBe(0);
    await value(edit(device, OTHER));

    await purge.release();
    for (const [what, write] of NEVER_BIN_WRITES) {
      const why = await refused<unknown>(write(device, BINNED));
      expect(why.local, what).toBe("item_not_found");
    }
    await expectTaken(device, server, BINNED, BIN_WRITES);
  });

  it("refuses a write to any item, and a create naming an ID or a natural key, while a trash that cut what it takes is out", async () => {
    const started = await copy("trash-cut");
    const { server, device } = started;
    const trash = await held(started, "trash", previewOf([NAMED], [], true));
    const named = () =>
      device.createItem({
        type: "core.note",
        id: "01900000-0000-7000-8000-0000000000c1",
        properties: { title: "named", body: "named" },
      });
    const underKey = () =>
      device.createItem({
        type: "core.note",
        sourceId: "a-key-no-item-holds",
        properties: { title: "keyed", body: "keyed" },
      });
    const writes = [
      ["an edit", () => edit(device, OTHER)],
      ["a change to a view", () => changeView(device, OTHER)],
      ["a change to a folder", () => changeFolder(device, OTHER)],
      ["a create naming an ID", named],
      ["a create naming a natural key", underKey],
    ] as const;

    for (const [what, write] of writes) {
      await expectBeingRemoved(write(), what);
    }
    expect(await value(device.queue())).toEqual([]);
    expect(sent(server, /^\/(views|folders)\//)).toBe(0);
    // The witness: a create naming neither is a new item, and is queued.
    await value(
      device.createItem({
        type: "core.note",
        properties: { title: "new", body: "new" },
      }),
    );

    await trash.release();
    for (const [what, write] of writes) {
      const outcome = await write();
      expect(outcome.ok ? "taken" : outcome.refusal.local, what).not.toBe(
        "item_being_removed",
      );
    }
    expect(sent(server, /^\/(views|folders)\//)).toBe(2);
  });

  it.each(["trash", "purge"] as const)(
    "refuses a second trash or purge of an item a %s holds, sending nothing",
    async (removal) => {
      const started = await copy(`held-again-${removal}`);
      const { server, device } = started;
      const first = await held(started, removal);
      const item = removal === "trash" ? NAMED : BINNED;
      const posts = () => sent(server, /^\/items\/(trash|[^/]+\/purge)$/);
      const before = posts();

      for (const [what, call] of [
        ["a trash", () => device.trashItems(previewOf([OTHER], [item]))],
        ["a purge", () => device.purgeItem(item)],
      ] as const) {
        await expectBeingRemoved(call(), what);
      }
      expect(posts()).toBe(before);

      // The witness: once it returns, the trash is sent.
      await first.release();
      await value(device.trashItems(previewOf([OTHER], [item])));
      expect(posts()).toBe(before + 1);
    },
  );

  it.each(["trash", "purge"] as const)(
    "refuses to release a write to an item a %s holds, leaving it as it was",
    async (removal) => {
      const started = await copy(`release-held-${removal}`);
      const { server, device, script } = started;
      const item = NAMED;
      // Refused unsent, for a create the server refused, so each can be
      // released and none keeps the removal from being asked.
      const made = await value(
        device.createItem({
          type: "core.note",
          properties: { title: "refused", body: "refused" },
        }),
      );
      const toMade = { about: [made.itemId!] };
      const toItem = await value(
        device.call<{ id: string }>("createEdge", {
          fromId: item,
          toId: made.itemId,
          edgeType: "about",
        }),
      );
      const underKey = await value(
        device.createItem({
          type: "core.note",
          source: SOURCE,
          sourceId: KEY_OF[item]!,
          properties: { title: "keyed", body: "keyed" },
          edges: toMade,
        }),
      );
      const other = await value(
        device.call<{ id: string; edgeId: string }>("createEdge", {
          fromId: OTHER,
          toId: made.itemId,
          edgeType: "parent-of",
        }),
      );
      const moved = await value(
        device.call<{ id: string }>("updateEdge", other.edgeId, {
          properties: {},
          baseVersion: 0,
          moves: { end: "from", to: item },
        }),
      );
      server.answer(
        "POST",
        "/items",
        refusal(400, "validation_error", "Not that one"),
      );
      server.copyAnswer(
        "GET",
        /^\/items\/[^/]+$/,
        refusal(404, "item_not_found", "Item not found"),
      );
      server.copyAnswer(
        "GET",
        /^\/edges\/[^/]+$/,
        refusal(404, "edge_not_found", "Edge not found"),
      );
      await value(device.drain());
      const releasable = [toItem.id, underKey.id, moved.id];
      const before = await queued(device);
      expect(
        before
          .filter((write) => releasable.includes(write.id))
          .map((write) => write.verdict?.verdict),
      ).toEqual(["refused", "refused", "refused"]);

      if (removal === "purge") {
        script.log = trashedLog(item);
        await value(device.catchUp());
        expect(await binned(device)).toContain(item);
      }
      const first = await held(started, removal, undefined, item);
      for (const id of releasable) {
        await expectBeingRemoved(device.release(id), "a release");
      }
      expect(await queued(device)).toEqual(before);

      // The witness: once it returns, each is released.
      await first.release();
      for (const id of releasable) {
        expect(await value(device.release(id))).toBe(true);
      }
    },
  );
});
