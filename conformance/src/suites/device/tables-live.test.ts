import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  type BindingCatchUpReport,
  BindingDevice,
  type Call,
} from "../../device/binding-adapter.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { HeldTables, Outcome, TableFill } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import { tapStream } from "../../utils/stream-tap.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary, requireModule } from "./harness.js";

const HOUR_MS = 60 * 60 * 1000;

let server: FreshServer;
let working: MarfaClient;
let operator: MarfaClient;
let minter: MarfaClient;
let counter = 0;
const bindings: BindingDevice[] = [];

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);

  server = await bootFreshServer("device-tables", QUIET_SCHEDULE);
  ({ working, operator } = clientsFor(server));
  minter = await everythingClient(server);
  await quiet(server, ["event-log-cleanup"], signal);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  for (const binding of bindings) await binding.close();
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

const STEPS = {
  columns: {
    count: { type: "integer", adds_up: "sum" },
    note: { type: "string" },
    at: { type: "datetime", adds_up: "max" },
  },
};

async function tableType(
  tables: Record<string, unknown> = { steps: STEPS },
): Promise<string> {
  counter += 1;
  const id = `user.tables-${String(counter)}`;
  const made = await working.registerType({
    id,
    fields: { title: { type: "string" } },
    tables,
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function itemOf(type: string): Promise<string> {
  const made = await working.createItem({
    type,
    properties: { title: "Steps" },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

type Operation = Record<string, unknown>;

async function write(
  item: string,
  operations: Operation[],
  table = "steps",
  client = working,
): Promise<{ id: string }[]> {
  const answer = await client.writeRows(item, table, { operations });
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return (answer.data as unknown as { results: { id: string }[] }).results;
}

async function filled(item: string, count: number, from = 0): Promise<void> {
  for (let at = 0; at < count; at += 1000) {
    const size = Math.min(1000, count - at);
    await write(
      item,
      Array.from({ length: size }, (_, row) => ({
        op: "put",
        values: { count: from + at + row },
      })),
    );
  }
}

interface Page {
  data: {
    id: string;
    values: Record<string, unknown>;
    updated_at: string;
    withheld?: string[];
    fingerprint?: string;
  }[];
  next_cursor: string | null;
}

/** The server's answer as a device's copy holds a row: the device core does not keep a version's fingerprint yet. */
function withoutFingerprint<T extends object>(row: T): Omit<T, "fingerprint"> {
  const { fingerprint: _kept, ...rest } = row as T & { fingerprint?: unknown };
  return rest;
}

async function serverPage(
  item: string,
  query: Record<string, string> = {},
  client = working,
): Promise<Page> {
  const page = await passedThroughPage(item, query, client);
  return { ...page, data: page.data.map(withoutFingerprint) };
}

/** A page exactly as the server answers it, which is what the command line prints when the copy does not hold the table. */
async function passedThroughPage(
  item: string,
  query: Record<string, string> = {},
  client = working,
): Promise<Page> {
  const search = new URLSearchParams(query).toString();
  const answer = await client.rawRequest<Page>(
    `/items/${item}/tables/steps/rows${search === "" ? "" : `?${search}`}`,
  );
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data;
}

async function serverRows(
  item: string,
  client = working,
): Promise<Page["data"]> {
  const rows: Page["data"] = [];
  let cursor: string | null = null;
  do {
    const page: Page = await serverPage(
      item,
      { limit: "1000", ...(cursor === null ? {} : { cursor }) },
      client,
    );
    rows.push(...page.data);
    cursor = page.next_cursor;
  } while (cursor !== null);
  return rows;
}

async function deviceRows(
  device: CliDevice,
  item: string,
): Promise<{ rows: Page["data"]; held: boolean[] }> {
  const rows: Page["data"] = [];
  const held: boolean[] = [];
  let cursor: string | null = null;
  do {
    const page: Page & { held: boolean } = value(
      await device.tableRead<Page>([
        "list",
        item,
        "steps",
        "--limit",
        "1000",
        ...(cursor === null ? [] : ["--cursor", cursor]),
      ]),
    );
    rows.push(...page.data);
    held.push(page.held);
    cursor = page.next_cursor;
  } while (cursor !== null);
  return { rows, held };
}

function deviceFor(label: string, key = server.workingKey): CliDevice {
  counter += 1;
  return new CliDevice({
    binary: requireBinary(),
    store: newStore(`tables-${label}-${String(counter)}`),
    url: server.apiUrl,
    key,
  });
}

async function hydrated(
  types: string[],
  label: string,
  key = server.workingKey,
): Promise<CliDevice> {
  const device = deviceFor(label, key);
  value(await device.hydrate(types, "library"));
  return device;
}

async function hydratedBinding(
  types: string[],
  label: string,
  key = server.workingKey,
): Promise<BindingDevice> {
  counter += 1;
  const device = await BindingDevice.start({
    module: requireModule(),
    store: newStore(`tables-${label}-${String(counter)}`),
    url: server.apiUrl,
    key,
  });
  bindings.push(device);
  value(await device.hydrate(types, "library"));
  return device;
}

const FILL_CLAIMED = "table-fill-claimed";
const WAITING_FOR_FILL = "stream-waiting-for-fill";

async function fillHeld(
  device: BindingDevice,
  type: string,
  signal: AbortSignal,
): Promise<{ held: Call<{ fill: unknown }> }> {
  await device.hooks.hold(FILL_CLAIMED);
  const held = device.call<{ fill: unknown }>("holdTable", type, "steps");
  await until(
    async () => held.settled || (await device.hooks.waiting(FILL_CLAIMED)) > 0,
    "the hold's fill taking the stream",
    signal,
  );
  expect(held.settled, "the hold did not wait at its fill").toBe(false);
  // A `Call` is a thenable, which an async function would await.
  return { held };
}

async function until(
  check: () => Promise<boolean> | boolean,
  what: string,
  signal: AbortSignal,
): Promise<void> {
  await pollUntil(
    what,
    async () => ((await check()) ? true : undefined),
    signal,
    50,
  );
}

function stateOf(
  held: HeldTables,
  item: string,
  name?: string,
): HeldTables["tables"][number] | undefined {
  return held.tables.find(
    (table) =>
      table.item === item && (name === undefined || table.table === name),
  );
}

async function keyFor(
  types: Record<string, string>,
): Promise<{ id: string; key: string }> {
  counter += 1;
  const minted = await minter.createKey({
    label: `tables-${String(counter)}`,
    source: `tables-${String(counter)}`,
    type_permissions: types,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return { id: minted.data.id, key: minted.data.key };
}

const NAMED = {
  columns: { count: { type: "integer" }, ref: { type: "item" } },
};

async function note(title: string): Promise<string> {
  const made = await working.createItem({
    type: "core.note",
    properties: { title },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function purge(item: string): Promise<void> {
  expect((await working.deleteItem(item)).ok).toBe(true);
  const out = await working.purgeItem(item);
  expect(out.ok, JSON.stringify(out.error)).toBe(true);
}

async function reached(
  device: CliDevice,
  item: string,
  state: string,
  rows: number,
  what: string,
  signal: AbortSignal,
): Promise<void> {
  let held: ReturnType<typeof stateOf>;
  await pollUntil(
    () =>
      `${what}: held ${JSON.stringify(held)}, not ${state} with ${String(rows)} rows`,
    async () => {
      held = stateOf(value(await device.heldTables()), item);
      return held?.state === state && held.rows === rows ? true : undefined;
    },
    signal,
  );
}

describe("which tables a device holds", () => {
  it("holds the table of each item of the type it names, and no table it was not asked to hold", async () => {
    const both = await tableType({ steps: STEPS, notes: STEPS });
    const other = await tableType();
    const chosen = await itemOf(both);
    const unchosen = await itemOf(other);
    await filled(chosen, 3);
    await write(chosen, [{ op: "put", values: { count: 1 } }], "notes");
    await filled(unchosen, 2);
    const device = await hydrated([both, other], "hold");

    const held = value(await device.holdTable(both, "steps"));
    expect(held.was_held).toBe(false);
    expect(held.fill).toMatchObject({ whole: 1, online: 0, unfilled: 0 });
    const tables = value(await device.heldTables());
    expect(tables.choices).toEqual([{ type: both, table: "steps" }]);
    expect(tables.tables).toEqual([
      { item: chosen, table: "steps", state: "whole", rows: 3 },
    ]);
    const unheld = value(
      await device.tableRead<Page>(["list", unchosen, "steps"]),
    );
    expect(unheld.held).toBe(false);
    expect(unheld.data).toHaveLength(2);
  });

  it("refuses to hold a table no type it names declares", async () => {
    const type = await tableType();
    await itemOf(type);
    const device = await hydrated([type], "unknown");
    const refused = await device.holdTable(type, "nothing");
    expect(refused.ok).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("invalid");
      expect(refused.refusal.raw).toContain("nothing");
    }
    expect(value(await device.heldTables()).choices).toEqual([]);
  });
});

describe("how a device fills a table", () => {
  it("fills a table whole across pages, and answers it from the copy with the server out of reach", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 2500);
    const own = await keyFor({ [type]: "write" });
    const device = await hydrated([type], "pages", own.key);
    const held = value(await device.holdTable(type, "steps"));
    expect(held.fill).toEqual({
      whole: 1,
      online: 0,
      unfilled: 0,
      pages: 3,
      rows: 2500,
      failed: 0,
      failure: null,
    });
    const expected = await serverRows(item);

    const revoked = await minter.revokeKey(own.id);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    const read = await deviceRows(device, item);
    expect(read.held).toEqual([true, true, true]);
    expect(read.rows).toEqual(expected);
    const one = value(
      await device.tableRead<Page["data"][number]>([
        "get",
        item,
        "steps",
        expected[7]!.id,
      ]),
    );
    expect(one).toEqual({ ...expected[7], held: true });
    const totals = value(
      await device.tableRead<{
        row_count: number;
        totals: Record<string, unknown>;
      }>(["totals", item, "steps"]),
    );
    expect(totals).toEqual({
      row_count: 2500,
      totals: { count: { sum: (2499 * 2500) / 2 }, at: { max: null } },
      held: true,
    });
  });

  it("carries on a fill cut off at a page from the page after the last one it took", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 3500);
    const device = await hydrated([type], "resume");
    await server.setFault("fail:table-rows-page=2");
    try {
      const cut = value(await device.holdTable(type, "steps"));
      expect(
        cut.fill,
        "the second page failed, so the fill did not finish",
      ).toMatchObject({ whole: 0, unfilled: 1, pages: 1, failed: 1 });
    } finally {
      await server.clearFault();
    }
    expect(stateOf(value(await device.heldTables()), item)).toEqual({
      item,
      table: "steps",
      state: "filling",
      rows: 1000,
    });
    const meanwhile = value(
      await device.tableRead<Page>(["list", item, "steps"]),
    );
    expect(meanwhile.held).toBe(false);
    expect(meanwhile.data).toEqual((await passedThroughPage(item)).data);

    const rest = value(await device.fillTables());
    expect(rest).toEqual({
      whole: 1,
      online: 0,
      unfilled: 0,
      pages: 3,
      rows: 2500,
      failed: 0,
      failure: null,
    });
    expect(stateOf(value(await device.heldTables()), item)?.rows).toBe(3500);
    expect((await deviceRows(device, item)).rows).toEqual(
      await serverRows(item),
    );
  });

  it("expires its copy when its key narrows between two pages of a fill, and holds the rows withheld once it fills again", async () => {
    const type = await tableType({ steps: NAMED });
    const item = await itemOf(type);
    const named = await note("named");
    for (const from of [0, 1000]) {
      await write(
        item,
        Array.from({ length: from === 0 ? 1000 : 500 }, (_, at) => ({
          op: "put",
          values: { count: from + at, ref: named },
        })),
      );
    }
    const own = await keyFor({ [type]: "read", "core.note": "read" });
    const reader = new MarfaClient({ baseUrl: server.apiUrl, apiKey: own.key });
    const device = await hydrated([type], "narrowed", own.key);
    await server.setFault("fail:table-rows-page=2");
    try {
      expect(value(await device.holdTable(type, "steps")).fill).toMatchObject({
        unfilled: 1,
        failed: 1,
      });
    } finally {
      await server.clearFault();
    }
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "filling",
      rows: 1000,
    });
    const narrowed = await minter.updateKey(own.id, {
      type_permissions: { [type]: "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);

    const refused = await device.fillTables();
    expect(refused.ok, "the second page was read under the earlier reach").toBe(
      false,
    );
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("copy_expired");
      expect(refused.refusal.raw).toContain("reach_changed");
    }
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "owed",
      rows: 0,
    });
    value(await device.hydrate([type], "library"));
    value(await device.catchUp());
    const expected = await serverRows(item, reader);
    expect(expected).toHaveLength(1500);
    expect(expected.every((row) => row.withheld?.[0] === "ref")).toBe(true);
    expect((await deviceRows(device, item)).rows).toEqual(expected);
  }, 90_000);

  it("reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 100_001);
    const device = await hydrated([type], "cap");
    const held = value(await device.holdTable(type, "steps"));
    expect(held.fill).toMatchObject({ whole: 0, online: 1, pages: 0, rows: 0 });
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "online",
      rows: 0,
    });
    const online = value(await device.tableRead<Page>(["list", item, "steps"]));
    expect(online.held).toBe(false);
    expect(online.data).toHaveLength(100);

    const first = (await serverPage(item, { limit: "1" })).data[0]!;
    await write(item, [{ op: "delete", id: first.id }]);
    const caught = value(await device.catchUp());
    expect(caught.tables).toMatchObject({ whole: 1, online: 0, rows: 100_000 });
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "whole",
      rows: 100_000,
    });
    const whole = value(await device.tableRead<Page>(["list", item, "steps"]));
    expect(whole.held).toBe(true);

    await write(item, [{ op: "put", values: { count: -1 } }]);
    value(await device.catchUp());
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "online",
      rows: 0,
    });
  }, 240_000);

  it("fills a table again each time a follow sees it come back within the cap", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 100_001);
    const device = await hydrated([type], "cap-follow");
    expect(value(await device.holdTable(type, "steps")).fill).toMatchObject({
      online: 1,
    });
    const follow = device.holdFollow(240);
    const reader = device.reopen({ reader: true });
    try {
      for (const round of [1, 2]) {
        const first = (await serverPage(item, { limit: "1" })).data[0]!;
        await write(item, [{ op: "delete", id: first.id }]);
        const at = `round ${String(round)}`;
        await reached(reader, item, "whole", 100_000, `${at}: within`, signal);
        await write(item, [{ op: "put", values: { count: -round } }]);
        await reached(reader, item, "online", 0, `${at}: past`, signal);
      }
    } finally {
      await follow.stop();
    }
  }, 300_000);

  it("fills a table held while a follow holds the stream, with no event to wake the follow, and tells the follow's caller it filled it", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 1500);
    const device = await hydratedBinding([type], "held-following");
    const follow = await device.follow();
    try {
      const seen = await itemOf(type);
      await until(
        () =>
          follow.changes.some(
            (change) => change.kind === "applied" && change.itemId === seen,
          ),
        "the follow applying an event",
        signal,
      );
      const held = value(
        await device.call<{ fill: unknown }>("holdTable", type, "steps"),
      );
      expect(held.fill, "the follow holds the stream").toBeNull();
      await until(
        async () => {
          const tables = value(await device.call<HeldTables>("heldTables"));
          const state = stateOf(tables, item);
          return state?.state === "whole" && state.rows === 1500;
        },
        "the follow filling the table",
        signal,
      );
      await until(
        () =>
          follow.changes.some(
            (change) =>
              change.kind === "tableFilled" &&
              change.itemId === item &&
              change.table === "steps",
          ),
        "the follow telling its caller it filled the table",
        signal,
      );
      // Later events let the listener drain fill notices already queued.
      for (const round of [1, 2]) {
        const sentinel = await itemOf(type);
        await until(
          () =>
            follow.changes.some(
              (change) =>
                change.kind === "applied" && change.itemId === sentinel,
            ),
          `the follow applying sentinel ${String(round)}`,
          signal,
        );
      }
      expect(
        follow.changes.filter(
          (change) => change.kind === "tableFilled" && change.itemId === item,
        ),
        "a table the follow filled once was told more than once",
      ).toHaveLength(1);
    } finally {
      expect(await follow.stop()).toBeNull();
    }
  });

  it("leaves its tables to the follow, answering null, when asked to fill them while a follow holds the stream", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 1500);
    const device = await hydratedBinding([type], "fill-asked-following");
    // The witness: with no follow holding the stream, the call answers its report.
    expect(
      value(await device.call<TableFill | null>("fillTables")),
      "no follow held the stream, so the call fills",
    ).toMatchObject({ whole: 0, unfilled: 0 });
    const follow = await device.follow();
    try {
      const seen = await itemOf(type);
      await until(
        () =>
          follow.changes.some(
            (change) => change.kind === "applied" && change.itemId === seen,
          ),
        "the follow applying an event",
        signal,
      );
      // A hold is the only way to owe a table to a running follow, and it
      // wakes the follow itself, so this shows the answer and the table the
      // follow fills, not what the call alone wakes.
      expect(
        value(await device.call<{ fill: unknown }>("holdTable", type, "steps"))
          .fill,
        "the follow holds the stream",
      ).toBeNull();
      expect(
        value(await device.call<TableFill | null>("fillTables")),
        "the call was answered with a report while the follow held the stream",
      ).toBeNull();
      await until(
        async () => {
          const tables = value(await device.call<HeldTables>("heldTables"));
          const state = stateOf(tables, item);
          return state?.state === "whole" && state.rows === 1500;
        },
        "the follow filling the table",
        signal,
      );
      await until(
        () =>
          follow.changes.some(
            (change) =>
              change.kind === "tableFilled" &&
              change.itemId === item &&
              change.table === "steps",
          ),
        "the follow telling its caller it filled the table",
        signal,
      );
      for (const round of [1, 2]) {
        const sentinel = await itemOf(type);
        await until(
          () =>
            follow.changes.some(
              (change) =>
                change.kind === "applied" && change.itemId === sentinel,
            ),
          `the follow applying sentinel ${String(round)}`,
          signal,
        );
      }
      expect(
        follow.changes.filter(
          (change) => change.kind === "tableFilled" && change.itemId === item,
        ),
        "a table the follow filled once was told more than once",
      ).toHaveLength(1);
    } finally {
      expect(await follow.stop()).toBeNull();
    }
  });

  it("waits for a hold's fill, then follows, when a follow starts while the fill runs", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 3);
    const device = await hydratedBinding([type], "fill-then-follow");
    const { held } = await fillHeld(device, type, signal);
    const before = await device.hooks.reached(WAITING_FOR_FILL);
    const follow = await device.follow();
    try {
      await until(
        async () =>
          follow.isOver ||
          (await device.hooks.reached(WAITING_FOR_FILL)) > before,
        "the follow waiting for the fill",
        signal,
      );
      expect(
        follow.isOver ? await follow.ended : "waiting",
        "the follow ended rather than wait for the fill",
      ).toBe("waiting");
      await device.hooks.release(FILL_CLAIMED);
      expect(value(await held).fill, "the hold left its table").not.toBeNull();
      const seen = await itemOf(type);
      await until(
        () =>
          follow.changes.some(
            (change) => change.kind === "applied" && change.itemId === seen,
          ),
        "the follow applying an event once the fill ended",
        signal,
      );
      expect(follow.isOver).toBe(false);
      expect(await follow.stop()).toBeNull();
    } finally {
      await device.hooks.release(FILL_CLAIMED);
      await follow.stop();
    }
  });

  it.for(["catches up", "hydrates"] as const)(
    "waits for a hold's fill, then %s, when one starts while the fill runs",
    async (call, { signal }) => {
      const type = await tableType();
      const item = await itemOf(type);
      await filled(item, 3);
      const device = await hydratedBinding(
        [type],
        call === "catches up" ? "fill-then-catch-up" : "fill-then-hydrate",
      );
      const { held } = await fillHeld(device, type, signal);
      const before = await device.hooks.reached(WAITING_FOR_FILL);
      const moving =
        call === "catches up"
          ? device.catchUp()
          : device.hydrate([type], "library");
      try {
        await until(
          async () =>
            moving.settled ||
            (await device.hooks.reached(WAITING_FOR_FILL)) > before,
          "the call waiting for the fill",
          signal,
        );
        expect(
          moving.settled ? await moving : "waiting",
          "the call was answered rather than wait for the fill",
        ).toBe("waiting");
      } finally {
        await device.hooks.release(FILL_CLAIMED);
      }
      expect(value(await held).fill, "the hold left its table").not.toBeNull();
      const answered: Outcome<unknown> = await moving;
      value(answered);
      const status = value(await device.status());
      expect(status.hydration).toBe("complete");
    },
  );

  it("fills every other table, and ends no catch-up or follow, while one table's page read keeps failing", async ({
    signal,
  }) => {
    const type = await tableType({ broken: STEPS, steps: STEPS });
    const item = await itemOf(type);
    await write(item, [{ op: "put", values: { count: 1 } }], "broken");
    await filled(item, 2);
    const device = await hydrated([type], "one-failing");
    await server.setFault("fail:table-rows-page=broken@always");
    try {
      const broken = value(await device.holdTable(type, "broken"));
      expect(broken.fill).toMatchObject({ whole: 0, unfilled: 1, failed: 1 });
      expect(broken.fill?.failure).toContain("broken");
      const steps = value(await device.holdTable(type, "steps"));
      expect(steps.fill).toMatchObject({
        whole: 1,
        unfilled: 1,
        rows: 2,
        failed: 1,
      });
      expect(value(await device.catchUp()).tables).toMatchObject({
        unfilled: 1,
        failed: 1,
      });

      // Written before the follow starts: a follow that lists the item's
      // tables between its creation and its row holds the empty table whole.
      const later = await itemOf(type);
      await write(later, [{ op: "put", values: { count: 1 } }], "broken");
      await filled(later, 3);
      const follow = device.holdFollow(60);
      const reader = device.reopen({ reader: true });
      try {
        await until(
          async () => {
            const state = stateOf(
              value(await reader.heldTables()),
              later,
              "steps",
            );
            return state?.state === "whole" && state.rows === 3;
          },
          "the follow filling the later item's steps past its broken table",
          signal,
        );
      } finally {
        await follow.stop();
      }
      expect(
        stateOf(value(await device.heldTables()), item, "broken"),
      ).toMatchObject({
        state: "filling",
        rows: 0,
      });
    } finally {
      await server.clearFault();
    }
    expect(value(await device.fillTables())).toMatchObject({
      whole: 2,
      unfilled: 0,
      failed: 0,
    });
  });

  it("answers a catch-up whose events committed as succeeded, naming the failure in tables, when its fill cannot reach the server", async () => {
    const type = await tableType();
    const device = await hydratedBinding([type], "fill-after-events");
    value(await device.call("holdTable", type, "steps"));
    const item = await itemOf(type);
    await write(item, [{ op: "put", values: { count: 1 } }]);
    await device.hooks.fail("table-fill-read");
    let caught: BindingCatchUpReport;
    try {
      caught = value(await device.catchUp());
    } finally {
      await device.hooks.fail("table-fill-read", false);
    }
    expect(caught.applied).toBeGreaterThan(0);
    expect(caught.tables).toMatchObject({ whole: 0, unfilled: 1, failed: 1 });
    expect(caught.tables.failure).toContain("steps");
    expect(
      value(await device.call<{ eventCursor: string }>("status")),
      "the copy kept the cursor of the events the catch-up took",
    ).toMatchObject({ eventCursor: caught.cursor });
    expect(
      stateOf(value(await device.call<HeldTables>("heldTables")), item, "steps")
        ?.state,
    ).toBe("owed");
    const again = value(await device.catchUp());
    expect(again.tables).toMatchObject({
      whole: 1,
      unfilled: 0,
      failed: 0,
      rows: 1,
    });
    expect(again.tables.failure ?? null).toBeNull();
  });

  it("fills a table again on the same stream once a read that failed for it is answered, after 30 seconds and then twice as long", async ({
    signal,
  }) => {
    const type = await tableType({ steps: STEPS, other: STEPS });
    const item = await itemOf(type);
    await write(item, [{ op: "put", values: { count: 1 } }]);
    const device = await hydratedBinding([type], "fill-again");
    value(await device.call("holdTable", type, "other"));
    const failures = () => device.hooks.reached("table-fill-failed");
    const held = async (table: string) =>
      stateOf(value(await device.call<HeldTables>("heldTables")), item, table);
    let others = 0;
    // A row of `other` each time, so the stream has a frame to read after the
    // clock moves and is never silent for as long as the clock moved.
    const pass = async (ms: number) => {
      await device.clock.advance(ms);
      others += 1;
      await write(item, [{ op: "put", values: { count: others } }], "other");
      await until(
        async () => (await held("other"))?.rows === others,
        "the follow applying the row of other",
        signal,
      );
    };
    await device.clock.manual();
    await server.setFault("fail:table-rows-page=steps@always");
    const follow = await device.follow();
    try {
      await until(
        async () => (await device.hooks.reached("follow-stream-had")) === 1,
        "the follow having its stream",
        signal,
      );
      expect(
        value(await device.call<{ fill: unknown }>("holdTable", type, "steps"))
          .fill,
        "the follow holds the stream",
      ).toBeNull();
      await until(
        async () => (await failures()) === 1,
        "the stream's fill reading steps",
        signal,
      );
      await pass(30_000);
      await until(
        async () => (await failures()) === 2,
        "the stream reading steps again 30 seconds after it failed",
        signal,
      );
      await pass(30_000);
      await new Promise((resolve) => setTimeout(resolve, 300));
      expect(
        await failures(),
        "the stream read steps again before twice the wait had passed",
      ).toBe(2);
      await server.clearFault();
      await pass(30_000);
      await until(
        async () => {
          const steps = await held("steps");
          return steps?.state === "whole" && steps.rows === 1;
        },
        "the stream filling steps once its read was answered",
        signal,
      );
      expect(
        await device.hooks.reached("follow-stream-had"),
        "the table was filled by a stream opened again, not the one whose read failed",
      ).toBe(1);
    } finally {
      expect(await follow.stop()).toBeNull();
      await server.clearFault();
      await device.clock.manual(false);
    }
  });
});

describe("applying rows.changed", () => {
  it("applies each rows.changed a follow reads, rows put, patched and deleted", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    const device = await hydrated([type], "follow");
    value(await device.holdTable(type, "steps"));
    const follow = device.holdFollow(60);
    const reader = device.reopen({ reader: true });
    const settled = async (what: string) => {
      const expected = await serverRows(item);
      let read: Awaited<ReturnType<typeof reader.tableRead<Page>>> | undefined;
      await pollUntil(
        () =>
          `${what}: the copy read ${JSON.stringify(read)}, not ${JSON.stringify(expected)}`,
        async () => {
          read = await reader.tableRead<Page>([
            "list",
            item,
            "steps",
            "--limit",
            "1000",
          ]);
          return read.ok &&
            read.value.held &&
            JSON.stringify(read.value.data) === JSON.stringify(expected)
            ? true
            : undefined;
        },
        signal,
        50,
      );
    };
    try {
      const [kept, gone] = await write(item, [
        { op: "put", values: { count: 1, note: "first" } },
        { op: "put", values: { count: 2 } },
      ]);
      await settled("the rows put");
      await write(item, [
        { op: "patch", id: kept!.id, values: { note: "patched" } },
      ]);
      await settled("the row patched");
      await write(item, [{ op: "delete", id: gone!.id }]);
      await settled("the row deleted");
      const later = await itemOf(type);
      await write(later, [{ op: "put", values: { count: 9 } }]);
      await reached(
        reader,
        later,
        "whole",
        1,
        "the later item's table",
        signal,
      );
    } finally {
      await follow.stop();
    }
  }, 90_000);

  it("applies the rows.changed of an undo and of its redo as any batch", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const [kept] = await write(item, [
      { op: "put", values: { count: 1, note: "kept" } },
    ]);
    const device = await hydrated([type], "undo");
    value(await device.holdTable(type, "steps"));
    const changed = await working.writeRows(item, "steps", {
      operations: [
        { op: "patch", id: kept!.id, values: { note: "patched" } },
        { op: "put", values: { count: 2 } },
      ],
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    const batch = changed.data.batch!;
    value(await device.catchUp());
    expect((await deviceRows(device, item)).rows).toHaveLength(2);
    const tap = await tapStream(server.apiUrl, server.workingKey);
    let redo: string;
    try {
      await tap.until(
        (seen) => seen.some((e) => e.event === "stream_live"),
        "the stream going live",
      );
      const undone = await working.undoBatch(item, "steps", batch);
      expect(undone.status, JSON.stringify(undone.error)).toBe(200);
      redo = undone.data.batch!;
      await tap.until(
        (seen) =>
          seen.some(
            (e) =>
              e.event === "rows.changed" &&
              (e.data as { undoes?: string }).undoes === batch,
          ),
        "the undo's rows.changed naming the batch it undid",
      );
    } finally {
      await tap.close();
    }
    value(await device.catchUp());
    const afterUndo = await serverRows(item);
    expect(afterUndo.map((row) => row.values.note)).toEqual(["kept"]);
    const read = await deviceRows(device, item);
    expect(read.held).toEqual([true]);
    expect(read.rows).toEqual(afterUndo);

    const redone = await working.undoBatch(item, "steps", redo);
    expect(redone.status, JSON.stringify(redone.error)).toBe(200);
    value(await device.catchUp());
    const afterRedo = await serverRows(item);
    expect(afterRedo).toHaveLength(2);
    expect((await deviceRows(device, item)).rows).toEqual(afterRedo);
  });

  it("reads the rows a rows.changed names without values, and removes those the server no longer holds", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const device = await hydrated([type], "ids");
    value(await device.holdTable(type, "steps"));
    const tap = await tapStream(server.apiUrl, server.workingKey);
    try {
      await tap.until(
        (seen) => seen.some((e) => e.event === "stream_live"),
        "the stream going live",
      );
      const long = "x".repeat(1000);
      const put = await write(
        item,
        Array.from({ length: 100 }, (_, at) => ({
          op: "put",
          values: { count: at, note: long },
        })),
      );
      await write(
        item,
        put.slice(0, 10).map((row) => ({ op: "delete", id: row.id })),
      );
      const seen = await tap.until(
        (got) => got.filter((e) => e.event === "rows.changed").length >= 2,
        "both batches on the stream",
      );
      const batches = seen.filter((e) => e.event === "rows.changed");
      expect(
        (batches[0]!.data as { values_included?: boolean }).values_included,
      ).toBe(false);
      // With the delete's own event hidden, only the read of the first
      // batch's rows can take the ten out.
      await server.setFault(`hide:event=${batches[1]!.id!}`);
      try {
        value(await device.catchUp());
      } finally {
        await server.clearFault();
      }
    } finally {
      await tap.close();
    }
    const expected = await serverRows(item);
    expect(expected).toHaveLength(90);
    expect((await deviceRows(device, item)).rows).toEqual(expected);
  });

  it("holds a row without the value withheld from its key, and answers it withheld", async () => {
    const type = await tableType({
      steps: { columns: { count: { type: "integer" }, ref: { type: "item" } } },
    });
    const item = await itemOf(type);
    const secret = await working.createItem({
      type: "core.note",
      properties: { title: "secret" },
    } as never);
    expect(secret.status).toBe(201);
    await write(item, [
      { op: "put", values: { count: 1, ref: secret.data.item.id } },
    ]);
    const narrow = await keyFor({ [type]: "read" });
    const reader = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: narrow.key,
    });
    const device = await hydrated([type], "withheld", narrow.key);
    value(await device.holdTable(type, "steps"));
    await write(item, [
      { op: "put", values: { count: 2, ref: secret.data.item.id } },
    ]);
    value(await device.catchUp());
    const expected = await serverRows(item, reader);
    expect(expected.map((row) => row.withheld)).toEqual([["ref"], ["ref"]]);
    // The witness: a key that reads the note sees the reference.
    expect((await serverRows(item)).map((row) => row.values.ref)).toEqual([
      secret.data.item.id,
      secret.data.item.id,
    ]);
    const read = await deviceRows(device, item);
    expect(read.held).toEqual([true]);
    expect(read.rows).toEqual(expected);
  });

  it("answers a row naming a purged item as the server does, withheld unless its key reads every type", async () => {
    const type = await tableType({ steps: NAMED });
    const item = await itemOf(type);
    const named = await note("purged later");
    await write(item, [
      { op: "put", values: { count: 1, ref: named } },
      { op: "put", values: { count: 2 } },
    ]);
    const narrow = await keyFor({ [type]: "read", "core.note": "read" });
    const reader = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: narrow.key,
    });
    const narrowDevice = await hydrated([type], "ref-narrow", narrow.key);
    const everyDevice = await hydrated([type], "ref-every");
    for (const device of [narrowDevice, everyDevice]) {
      value(await device.holdTable(type, "steps"));
      const before = await deviceRows(device, item);
      expect(
        before.rows.find((row) => row.values.count === 1)?.values.ref,
      ).toBe(named);
    }
    await purge(named);
    for (const device of [narrowDevice, everyDevice]) {
      value(await device.catchUp());
    }
    const narrowed = await serverRows(item, reader);
    expect(narrowed.find((row) => row.values.count === 1)?.withheld).toEqual([
      "ref",
    ]);
    const narrowRead = await deviceRows(narrowDevice, item);
    expect(narrowRead.held).toEqual([true]);
    expect(narrowRead.rows).toEqual(narrowed);
    const every = await serverRows(item);
    expect(every.find((row) => row.values.count === 1)?.values.ref).toBe(named);
    expect((await deviceRows(everyDevice, item)).rows).toEqual(every);
  });

  it("tells a follow rows.changed for each table that reading rows again after a purge changes", async ({
    signal,
  }) => {
    const type = await tableType({ steps: NAMED });
    const item = await itemOf(type);
    const unchanged = await itemOf(type);
    const named = await note("purged while followed");
    await write(item, [{ op: "put", values: { count: 1, ref: named } }]);
    await write(unchanged, [{ op: "put", values: { count: 2 } }]);
    const narrow = await keyFor({ [type]: "read", "core.note": "read" });
    const device = await hydratedBinding([type], "purge-told", narrow.key);
    value(await device.call("holdTable", type, "steps"));
    const follow = await device.follow();
    try {
      await purge(named);
      await until(
        () =>
          follow.changes.some(
            (change) =>
              change.kind === "applied" &&
              change.event === "rows.changed" &&
              change.itemId === item,
          ),
        "rows.changed told for the item whose row names the purged note",
        signal,
      );
      const page = value(
        await device.call<Page & { held: boolean }>("tableRows", item, "steps"),
      );
      expect(page.held).toBe(true);
      expect(page.data[0]?.withheld).toEqual(["ref"]);
      expect(
        follow.changes.filter(
          (change) => change.kind === "applied" && change.itemId === unchanged,
        ),
      ).toEqual([]);
    } finally {
      expect(await follow.stop()).toBeNull();
    }
  });

  it("carries on past a rows.changed without values whose item is purged before it reads the rows", async () => {
    const type = await tableType();
    const purged = await itemOf(type);
    const kept = await itemOf(type);
    const device = await hydrated([type], "ids-purged");
    value(await device.holdTable(type, "steps"));
    const long = "x".repeat(1000);
    await write(
      purged,
      Array.from({ length: 100 }, (_, at) => ({
        op: "put",
        values: { count: at, note: long },
      })),
    );
    await purge(purged);
    await write(kept, [{ op: "put", values: { count: 7 } }]);

    for (const round of ["first", "second"]) {
      const caught = await device.catchUp();
      expect(caught.ok, `${round} catch-up: ${JSON.stringify(caught)}`).toBe(
        true,
      );
    }
    expect(value(await device.heldTables()).tables).toEqual([
      { item: kept, table: "steps", state: "whole", rows: 1 },
    ]);
    expect((await deviceRows(device, kept)).rows).toEqual(
      await serverRows(kept),
    );
  });

  it("empties a table whose rows a rows.changed names it cannot read, fills it again, and applies the events after it", async () => {
    const type = await tableType({ unread: STEPS, steps: STEPS });
    const item = await itemOf(type);
    const later = await itemOf(type);
    await write(item, [{ op: "put", values: { count: 1 } }], "unread");
    const device = await hydrated([type], "ids-failed");
    value(await device.holdTable(type, "unread"));
    value(await device.holdTable(type, "steps"));
    expect(
      stateOf(value(await device.heldTables()), item, "unread"),
    ).toMatchObject({ state: "whole", rows: 1 });
    const long = "x".repeat(1000);
    await write(
      item,
      Array.from({ length: 100 }, (_, at) => ({
        op: "put",
        values: { count: at, note: long },
      })),
      "unread",
    );
    await write(later, [{ op: "put", values: { count: 7 } }]);
    await server.setFault("fail:table-rows-page=unread@always");
    try {
      const caught = await device.catchUp();
      expect(caught.ok, JSON.stringify(caught)).toBe(true);
      expect(value(caught).tables).toMatchObject({ unfilled: 1, failed: 1 });
      const held = value(await device.heldTables());
      expect(stateOf(held, item, "unread")).toMatchObject({
        state: "filling",
        rows: 0,
      });
      expect(stateOf(held, later, "steps")).toMatchObject({
        state: "whole",
        rows: 1,
      });
    } finally {
      await server.clearFault();
    }
    value(await device.fillTables());
    expect(
      stateOf(value(await device.heldTables()), item, "unread"),
    ).toMatchObject({ state: "whole", rows: 101 });
  });

  it("empties a table it cannot read again after a purge, fills it again, and goes on following", async ({
    signal,
  }) => {
    const type = await tableType({ unread: NAMED, steps: STEPS });
    const item = await itemOf(type);
    const named = await note("purged while unreadable");
    await write(
      item,
      [{ op: "put", values: { count: 1, ref: named } }],
      "unread",
    );
    const narrow = await keyFor({ [type]: "read", "core.note": "read" });
    const device = await hydratedBinding([type], "purge-unread", narrow.key);
    value(await device.call("holdTable", type, "unread"));
    value(await device.call("holdTable", type, "steps"));
    const before = value(
      await device.call<Page & { held: boolean }>("tableRows", item, "unread"),
    );
    expect(before.held).toBe(true);
    expect(before.data[0]?.values.ref).toBe(named);
    await server.setFault("fail:table-rows-page=unread@always");
    let later = "";
    const follow = await device.follow();
    try {
      await purge(named);
      later = await itemOf(type);
      await write(later, [{ op: "put", values: { count: 7 } }]);
      await until(
        async () => {
          const state = stateOf(
            value(await device.call<HeldTables>("heldTables")),
            later,
            "steps",
          );
          return state?.state === "whole" && state.rows === 1;
        },
        "the follow going on past the purge",
        signal,
      );
      expect(
        follow.changes.some(
          (change) =>
            change.kind === "applied" &&
            change.event === "rows.changed" &&
            change.itemId === item,
        ),
        "rows.changed was not told for the table emptied",
      ).toBe(true);
      expect(
        follow.changes.filter((change) => change.kind === "serverUnreachable"),
      ).toEqual([]);
      const held = stateOf(
        value(await device.call<HeldTables>("heldTables")),
        item,
        "unread",
      );
      expect(held?.rows).toBe(0);
      expect(held?.state).not.toBe("whole");
    } finally {
      expect(await follow.stop()).toBeNull();
      await server.clearFault();
    }
    value(await device.call("fillTables"));
    const page = value(
      await device.call<Page & { held: boolean }>("tableRows", item, "unread"),
    );
    expect(page.held).toBe(true);
    expect(page.data[0]?.withheld).toEqual(["ref"]);
  });

  it("removes the rows of a table it lets go of, and of an item that is purged", async () => {
    const type = await tableType();
    const kept = await itemOf(type);
    const purged = await itemOf(type);
    await filled(kept, 2);
    await filled(purged, 3);
    const device = await hydrated([type], "gone");
    value(await device.holdTable(type, "steps"));
    expect(stateOf(value(await device.heldTables()), purged)).toMatchObject({
      state: "whole",
      rows: 3,
    });
    expect((await working.deleteItem(purged)).ok).toBe(true);
    const out = await working.purgeItem(purged);
    expect(out.ok, JSON.stringify(out.error)).toBe(true);
    value(await device.catchUp());
    expect(value(await device.heldTables()).tables).toEqual([
      { item: kept, table: "steps", state: "whole", rows: 2 },
    ]);

    expect(value(await device.letGoTable(type, "steps")).was_held).toBe(true);
    expect(value(await device.heldTables())).toEqual({
      choices: [],
      tables: [],
    });
    const read = value(await device.tableRead<Page>(["list", kept, "steps"]));
    expect(read.held).toBe(false);
    expect(read.data).toHaveLength(2);
  });

  it("removes the rows of a table its type no longer declares", async () => {
    const type = await tableType({ steps: STEPS, extra: STEPS });
    const item = await itemOf(type);
    await write(item, [{ op: "put", values: { count: 1 } }], "extra");
    const device = await hydrated([type], "removed");
    value(await device.holdTable(type, "extra"));
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      table: "extra",
      state: "whole",
      rows: 1,
    });
    const changed = await working.replaceType(
      type,
      {
        id: type,
        fields: { title: { type: "string" } },
        tables: { steps: STEPS },
      },
      true,
    );
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    value(await device.catchUp());
    expect(value(await device.heldTables()).tables).toEqual([]);
  });
});

describe("choosing the columns of a read on a device", () => {
  let item: string;
  let rows: string[];
  let secret: string;
  let reader: MarfaClient;
  let held: CliDevice;
  let unheld: CliDevice;

  beforeAll(async () => {
    const type = await tableType({ steps: NAMED });
    item = await itemOf(type);
    secret = await note("kept from the reader");
    const open = await note("open to the reader");
    rows = (
      await write(
        item,
        Array.from({ length: 7 }, (_, at) => ({
          op: "put",
          values: {
            count: at,
            ...(at % 2 === 0 ? { ref: secret } : { ref: open }),
          },
        })),
      )
    ).map((result) => result.id);
    const narrow = await keyFor({ [type]: "read", "core.note": "read" });
    const hidden = await keyFor({ [type]: "read" });
    reader = new MarfaClient({ baseUrl: server.apiUrl, apiKey: hidden.key });
    held = await hydrated([type], "columns-held", hidden.key);
    value(await held.holdTable(type, "steps"));
    unheld = await hydrated([type], "columns-unheld", narrow.key);
  });

  async function walked(
    device: CliDevice,
    flags: string[],
    query: Record<string, string>,
  ): Promise<{ local: Page["data"]; remote: Page["data"] }> {
    const local: Page["data"] = [];
    let cursor: string | null = null;
    let pages = 0;
    do {
      const page: Page & { held: boolean } = value(
        await device.tableRead<Page>([
          "list",
          item,
          "steps",
          ...flags,
          ...(cursor === null ? [] : ["--cursor", cursor]),
        ]),
      );
      local.push(...page.data);
      cursor = page.next_cursor;
      pages += 1;
    } while (cursor !== null && pages < 20);
    const remote: Page["data"] = [];
    let next: string | null = null;
    do {
      const page: Page = await serverPage(
        item,
        { ...query, ...(next === null ? {} : { cursor: next }) },
        reader,
      );
      remote.push(...page.data);
      next = page.next_cursor;
    } while (next !== null);
    return { local, remote };
  }

  it("answers only the columns named from the copy as the server does, a withheld column named in withheld only when it is named", async () => {
    const asked: [string[], Record<string, string>][] = [
      [["--columns", "count"], { columns: "count" }],
      [["--columns", "ref"], { columns: "ref" }],
      [["--columns", "ref,count,ref"], { columns: "ref,count,ref" }],
      [
        ["--columns", "count", "--sort", "values.ref", "--limit", "3"],
        { columns: "count", sort: "values.ref", limit: "3" },
      ],
      [
        [
          "--columns",
          "ref",
          "--filter",
          "values.count gt 2",
          "--sort",
          "values.count",
          "--direction",
          "desc",
          "--limit",
          "2",
        ],
        {
          columns: "ref",
          filter: "values.count gt 2",
          sort: "values.count",
          direction: "desc",
          limit: "2",
        },
      ],
    ];
    for (const [flags, query] of asked) {
      const { local, remote } = await walked(held, flags, query);
      expect(local, JSON.stringify(query)).toEqual(remote);
      expect(local.length, JSON.stringify(query)).toBeGreaterThan(0);
    }
    const onlyCount = await walked(held, ["--columns", "count"], {
      columns: "count",
    });
    for (const row of onlyCount.local) {
      expect(Object.keys(row.values)).toEqual(["count"]);
      expect(row).not.toHaveProperty("withheld");
    }
    const onlyRef = await walked(held, ["--columns", "ref"], {
      columns: "ref",
    });
    const closed = onlyRef.local.filter((row) => row.withheld !== undefined);
    expect(closed.length).toBeGreaterThan(0);
    for (const row of closed) {
      expect(row.withheld).toEqual(["ref"]);
      expect(row.values).toEqual({});
    }
    for (const row of rows) {
      for (const columns of ["count", "ref", "ref,count"]) {
        const local = value(
          await held.tableRead<Page["data"][number]>([
            "get",
            item,
            "steps",
            row,
            "--columns",
            columns,
          ]),
        );
        const remote = await reader.getRow(item, "steps", row, columns);
        expect(remote.status, JSON.stringify(remote.error)).toBe(200);
        expect(local, columns).toEqual({
          ...withoutFingerprint(remote.data),
          held: true,
        });
      }
    }
  });

  it("continues a cursor from the copy whether or not the page that answered it or the read that continues it names columns", async () => {
    const baseline = (await serverRows(item, reader)).map((row) => row.id);
    for (const [first, then] of [
      ["count", undefined],
      [undefined, "ref"],
      ["ref", "count"],
    ]) {
      const seen: string[] = [];
      let cursor: string | null = null;
      for (let page = 0; page < 10; page++) {
        const columns = page === 0 ? first : then;
        const read: Page & { held: boolean } = value(
          await held.tableRead<Page>([
            "list",
            item,
            "steps",
            "--limit",
            "3",
            ...(columns === undefined ? [] : ["--columns", columns]),
            ...(cursor === null ? [] : ["--cursor", cursor]),
          ]),
        );
        expect(read.held).toBe(true);
        seen.push(...read.data.map((row) => row.id));
        cursor = read.next_cursor;
        if (cursor === null) break;
      }
      expect(seen, `${String(first)} then ${String(then)}`).toEqual(baseline);
    }
  });

  it("refuses from the copy a columns list the server refuses, naming columns", async () => {
    const lists = ["nothing", "count,", ",count", "count,,ref", "", "id"];
    for (const columns of lists) {
      const remote = await reader.rawRequest(
        `/items/${item}/tables/steps/rows?${new URLSearchParams({ columns }).toString()}`,
      );
      expect(remote.status, `the server refuses ${columns}`).toBe(400);
      for (const args of [
        ["list", item, "steps", "--columns", columns],
        ["get", item, "steps", rows[0]!, "--columns", columns],
      ]) {
        const local = await held.tableRead(args);
        expect(local.ok, JSON.stringify(args)).toBe(false);
        if (!local.ok) {
          expect(local.refusal.code, local.refusal.raw).toBe("validation");
          expect(local.refusal.raw).toContain("validation_error");
          expect(local.refusal.raw).toContain("columns");
        }
      }
    }
    const long = Array(65).fill("count").join(",");
    expect(
      (await held.tableRead(["list", item, "steps", "--columns", long])).ok,
    ).toBe(false);
    expect(
      (
        await held.tableRead([
          "list",
          item,
          "steps",
          "--columns",
          Array(64).fill("count").join(","),
        ])
      ).ok,
    ).toBe(true);
  });

  it("asks the server for the columns when the copy does not hold the table", async () => {
    const page = value(
      await unheld.tableRead<Page>([
        "list",
        item,
        "steps",
        "--columns",
        "ref",
        "--limit",
        "7",
      ]),
    );
    expect(page.held).toBe(false);
    const expected = await passedThroughPage(item, {
      columns: "ref",
      limit: "7",
    });
    expect(page.data).toEqual(expected.data);
    for (const row of page.data)
      expect(Object.keys(row.values)).toEqual(["ref"]);
    const one = value(
      await unheld.tableRead<Page["data"][number]>([
        "get",
        item,
        "steps",
        rows[0]!,
        "--columns",
        "count",
      ]),
    );
    expect(one.held).toBe(false);
    expect(one.values).toEqual({ count: 0 });
    const refused = await unheld.tableRead([
      "get",
      item,
      "steps",
      rows[0]!,
      "--columns",
      "nothing",
    ]);
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.raw).toContain("columns");
  });
});

describe("reading a table on a device", () => {
  let item: string;
  let device: CliDevice;

  beforeAll(async () => {
    const type = await tableType();
    item = await itemOf(type);
    await write(
      item,
      Array.from({ length: 30 }, (_, at) => ({
        op: "put",
        values: {
          ...(at % 4 === 0 ? {} : { count: at % 7 }),
          ...(at % 3 === 0
            ? { note: `note ${String.fromCharCode(97 + (at % 5))}` }
            : {}),
          ...(at % 5 === 0
            ? {}
            : {
                at: `2026-0${String(1 + (at % 9))}-01T0${String(at % 10)}:00:00Z`,
              }),
        },
      })),
    );
    device = await hydrated([type], "reads");
    value(await device.holdTable(type, "steps"));
  });

  it("pages, filters, sorts and totals from the copy as the server does", async () => {
    const asked: Record<string, string>[] = [
      { limit: "7" },
      { limit: "4", sort: "values.count", direction: "desc" },
      { limit: "6", sort: "values.note" },
      { limit: "5", sort: "updated_at", direction: "desc" },
      { limit: "8", sort: "values.at" },
      { filter: "values.count gt 3" },
      { filter: 'values.note contains "a" OR values.count eq 2' },
      { filter: "values.at not_exists", sort: "values.count" },
      { filter: 'values.at gte "2026-05-01T00:00:00Z"' },
    ];
    for (const query of asked) {
      const flags = Object.entries(query).flatMap(([name, given]) => [
        `--${name}`,
        given,
      ]);
      const walked: Page["data"] = [];
      let cursor: string | null = null;
      let pages = 0;
      do {
        const page: Page & { held: boolean } = value(
          await device.tableRead<Page>([
            "list",
            item,
            "steps",
            ...flags,
            ...(cursor === null ? [] : ["--cursor", cursor]),
          ]),
        );
        expect(page.held).toBe(true);
        walked.push(...page.data);
        cursor = page.next_cursor;
        if (cursor !== null) {
          expect(cursor, JSON.stringify(query)).toMatch(
            /^[A-Za-z][A-Za-z0-9_-]{0,99}$/,
          );
        }
        pages += 1;
      } while (cursor !== null && pages < 50);
      const expected: Page["data"] = [];
      let next: string | null = null;
      do {
        const page: Page = await serverPage(item, {
          ...query,
          ...(next === null ? {} : { cursor: next }),
        });
        expected.push(...page.data);
        next = page.next_cursor;
      } while (next !== null);
      expect(walked, JSON.stringify(query)).toEqual(expected);
    }
    for (const filter of [
      undefined,
      "values.count lt 4",
      'values.note starts_with "note b"',
    ]) {
      const local = value(
        await device.tableRead<Record<string, unknown>>([
          "totals",
          item,
          "steps",
          ...(filter === undefined ? [] : ["--filter", filter]),
        ]),
      );
      const remote = await working.rawRequest<Record<string, unknown>>(
        `/items/${item}/tables/steps/totals${filter === undefined ? "" : `?filter=${encodeURIComponent(filter)}`}`,
      );
      expect(remote.status).toBe(200);
      expect(local, filter).toEqual({ ...remote.data, held: true });
    }
  });

  it("reads a table in its declared order from the copy as the server does", async () => {
    const ordered = await tableType({
      steps: { ...STEPS, order: "at" },
    });
    const own = await itemOf(ordered);
    const times = [
      "2026-01-01T10:00:00+05:00",
      "2026-01-01T06:00:00Z",
      "2026-01-01",
      "2026-01-01T01:00:00.500-03:00",
      "2025-12-31T23:30+00:00",
      "2026-01-01T06:00:00Z",
    ];
    await write(own, [
      ...times.map((at) => ({ op: "put", values: { at, count: 1 } })),
      { op: "put", values: { count: 2 } },
      { op: "put", values: { count: 3 } },
    ]);
    const copy = await hydrated([ordered], "declared");
    value(await copy.holdTable(ordered, "steps"));
    const asked: Record<string, string>[] = [
      { limit: "3" },
      { limit: "2", direction: "desc" },
      { limit: "4", sort: "id" },
      { limit: "4", sort: "values.at" },
    ];
    for (const query of asked) {
      const flags = Object.entries(query).flatMap(([name, given]) => [
        `--${name}`,
        given,
      ]);
      const walked: Page["data"] = [];
      let cursor: string | null = null;
      let pages = 0;
      do {
        const page: Page & { held: boolean } = value(
          await copy.tableRead<Page>([
            "list",
            own,
            "steps",
            ...flags,
            ...(cursor === null ? [] : ["--cursor", cursor]),
          ]),
        );
        expect(page.held).toBe(true);
        walked.push(...page.data);
        cursor = page.next_cursor;
        pages += 1;
      } while (cursor !== null && pages < 50);
      const expected: Page["data"] = [];
      let next: string | null = null;
      do {
        const page: Page = await serverPage(own, {
          ...query,
          ...(next === null ? {} : { cursor: next }),
        });
        expected.push(...page.data);
        next = page.next_cursor;
      } while (next !== null);
      expect(walked, JSON.stringify(query)).toEqual(expected);
      expect(walked).toHaveLength(times.length + 2);
    }
    const first: Page = await serverPage(own, { limit: "1" });
    expect(first.data[0]?.values.at).toBe("2025-12-31T23:30+00:00");
  });

  it("refuses from the copy what the server refuses", async () => {
    const refused: [string, string[], Record<string, string>][] = [
      ["limit", ["--limit", "0"], { limit: "0" }],
      ["limit", ["--limit", "1001"], { limit: "1001" }],
      [
        "filter",
        ["--filter", "values.nothing eq 1"],
        { filter: "values.nothing eq 1" },
      ],
      [
        "filter",
        ["--filter", "properties.title eq 1"],
        { filter: "properties.title eq 1" },
      ],
      ["sort", ["--sort", "values.nothing"], { sort: "values.nothing" }],
      ["cursor", ["--cursor", "nonsense"], { cursor: "nonsense" }],
    ];
    for (const [field, flags, query] of refused) {
      const remote = await working.rawRequest(
        `/items/${item}/tables/steps/rows?${new URLSearchParams(query).toString()}`,
      );
      expect(remote.status, `the server refuses ${field}`).toBe(400);
      const local = await device.tableRead(["list", item, "steps", ...flags]);
      expect(local.ok, field).toBe(false);
      if (!local.ok) {
        expect(local.refusal.code, local.refusal.raw).toBe("validation");
        expect(local.refusal.raw).toContain("validation_error");
        expect(local.refusal.raw).toContain(field);
      }
    }
  });

  it("answers the table of an item in the bin from the server, and from the copy once it is back", async () => {
    const type = await tableType();
    const binned = await itemOf(type);
    await filled(binned, 4);
    const own = await hydrated([type], "bin");
    value(await own.holdTable(type, "steps"));
    expect((await working.deleteItem(binned)).ok).toBe(true);
    value(await own.catchUp());
    const read = await own.tableRead<Page>(["list", binned, "steps"]);
    expect(read.ok).toBe(false);
    if (!read.ok) expect(read.refusal.raw).toContain("item_not_found");
    expect(stateOf(value(await own.heldTables()), binned)).toMatchObject({
      state: "whole",
      rows: 4,
    });
    expect((await working.restoreItem(binned)).ok).toBe(true);
    value(await own.catchUp());
    const back = value(await own.tableRead<Page>(["list", binned, "steps"]));
    expect(back.held).toBe(true);
    expect(back.data).toEqual((await serverPage(binned)).data);
  });

  it("answers a local search with the items alone, though the copy holds the rows the server's search answers", async () => {
    const type = await tableType({
      steps: {
        columns: {
          ...STEPS.columns,
          note: { type: "string", searchable: true },
        },
      },
    });
    const item = await itemOf(type);
    counter += 1;
    const word = `zyxrow${String(counter)}`;
    await write(item, [
      { op: "put", values: { count: 1, note: `${word} in a searchable row` } },
    ]);
    const own = await hydrated([type], "search-rows");
    value(await own.holdTable(type, "steps"));

    // The witness: the server's search answers the row, and the copy holds it.
    const served = await working.search(word, { limit: 50 });
    expect(served.status, JSON.stringify(served.error)).toBe(200);
    expect(
      served.data.data.map((hit) => hit.row?.table),
      "the server's search did not answer the row, so a device's silence proves nothing",
    ).toEqual(["steps"]);
    const held = await deviceRows(own, item);
    expect(held.held).toEqual([true]);
    expect(held.rows.map((row) => row.values.note)).toEqual([
      `${word} in a searchable row`,
    ]);

    // The copy answers a local search from its items, and finds the item by
    // its own title, so the search does reach the item.
    expect(
      value(await own.search(word)),
      "a local search answered a hit for a row of a table",
    ).toEqual([]);
    expect(value(await own.search("Steps")).map((hit) => hit.item.id)).toEqual([
      item,
    ]);
  });
});

describe("telling an app which tables changed", () => {
  it("names the table a fill filled and a later change to it, and no table when none changed", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const other = await itemOf(type);
    for (const held of [item, other]) {
      await write(held, [
        { op: "put", values: { count: 1 } },
        { op: "put", values: { count: 2 } },
      ]);
    }
    const device = await hydrated([type], "changed-tables");
    const start = value(await device.changed());

    const hold = value(await device.holdTable(type, "steps"));
    expect(hold.fill?.whole).toBe(2);
    const filledBy = value(await device.changed({ since: start.cursor }));
    expect(
      [filledBy.everything, filledBy.tables.map((table) => table.table)],
      "a fill that made two tables whole did not name them",
    ).toEqual([false, ["steps", "steps"]]);
    expect(filledBy.tables.map((table) => table.item).sort()).toEqual(
      [item, other].sort(),
    );

    const quiet = value(await device.changed({ since: filledBy.cursor }));
    expect(
      [quiet.everything, quiet.tables],
      "a table was named though nothing had changed it",
    ).toEqual([false, []]);

    await write(item, [{ op: "put", values: { count: 3 } }]);
    const caught = value(await device.catchUp());
    expect(
      caught.changed_tables,
      "a catch-up that brought a row to one table named no table, or another",
    ).toEqual([{ item, table: "steps" }]);
    const later = value(await device.changed({ since: quiet.cursor }));
    expect(later.tables).toEqual([{ item, table: "steps" }]);

    expect(value(await device.catchUp()).changed_tables).toEqual([]);
    expect(
      value(await device.changed({ since: later.cursor })).tables,
      "a table was named again once it was read",
    ).toEqual([]);
  }, 60_000);
});

describe("telling an app which tables a catch-up filled", () => {
  it("names a table that only a catch-up filled, though no row of it was written", async () => {
    const type = await tableType();
    const held = await itemOf(type);
    await write(held, [{ op: "put", values: { count: 1 } }]);
    const device = await hydrated([type], "changed-by-catch-up");
    value(await device.holdTable(type, "steps"));
    value(await device.catchUp());

    const arrived = await itemOf(type);
    const caught = value(await device.catchUp());
    expect(
      caught.tables.whole,
      "the catch-up did not fill the table of the item that arrived, so it proves nothing about naming a fill",
    ).toBe(1);
    expect(
      caught.changed_tables,
      "a table made whole by the catch-up's fill alone, with no event for a row, was not named",
    ).toEqual([{ item: arrived, table: "steps" }]);

    const again = value(await device.catchUp());
    expect(
      [again.tables.whole, again.changed_tables],
      "a catch-up that filled nothing named a table",
    ).toEqual([0, []]);
  }, 60_000);
});

describe("telling an app more tables changed than it would take", () => {
  it("answers everything when more tables changed than it would take, though few items changed", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const other = await itemOf(type);
    for (const held of [item, other]) {
      await write(held, [{ op: "put", values: { count: 1 } }]);
    }
    const device = await hydrated([type], "changed-tables-most");
    const start = value(await device.changed());
    value(await device.holdTable(type, "steps"));

    const wide = value(await device.changed({ since: start.cursor, most: 2 }));
    expect(
      [wide.everything, wide.items, wide.tables.length],
      "the witness failed: two tables changed, and a limit of two did not name them with no item",
    ).toEqual([false, [], 2]);
    const narrow = value(
      await device.changed({ since: start.cursor, most: 1 }),
    );
    expect(
      [narrow.everything, narrow.tables],
      "more tables changed than the limit, with items under it, and the device named them",
    ).toEqual([true, []]);
  }, 60_000);
});

describe("a gap in the stream", () => {
  it("fills its tables again when its cursor ages out, with the rows changed meanwhile", async ({
    signal,
  }) => {
    const type = await tableType();
    const item = await itemOf(type);
    await filled(item, 5);
    const device = await hydrated([type], "gap");
    value(await device.holdTable(type, "steps"));
    const config = (await operator.getConfig()).data as Record<string, unknown>;
    const set = await operator.updateConfig({
      ...config,
      event_log_retention_days: 1,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const first = (await serverPage(item, { limit: "1" })).data[0]!;
    await write(item, [
      { op: "delete", id: first.id },
      { op: "put", values: { count: 50 } },
    ]);
    await movedClock(server).advance(2 * 24 * HOUR_MS);
    await write(item, [{ op: "put", values: { count: 51 } }]);
    // The sweep keeps what the webhook sender has not passed, which it does
    // soon after each write.
    let deleted = 0;
    for (let tries = 0; deleted < 3 && tries < 50; tries += 1) {
      const swept = await runJob(server, "event-log-cleanup", signal);
      expect(swept.outcome).toBe("succeeded");
      deleted += (swept.result as { deleted: number }).deleted;
      if (deleted < 3) await new Promise((resolve) => setTimeout(resolve, 100));
    }

    const expired = await device.catchUp();
    expect(expired.ok, "the log no longer holds the copy's cursor").toBe(false);
    expect(stateOf(value(await device.heldTables()), item)).toMatchObject({
      state: "owed",
      rows: 0,
    });
    value(await device.hydrate([type], "library"));
    value(await device.catchUp());
    const read = await deviceRows(device, item);
    expect(read.held).toEqual([true]);
    expect(read.rows).toEqual(await serverRows(item));
  });
});
