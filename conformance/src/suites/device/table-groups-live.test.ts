import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE } from "../../utils/moved-clock.js";
import { clientsFor, everythingClient } from "../../utils/own-blob-server.js";
import { requireBinary } from "./harness.js";

/**
 * Totals by group on a device (`device.md`, "Totals by group on a device"),
 * against a fresh server and the real binary: the copy groups a table it
 * holds whole as the server does, with the waiting writes laid over, in the
 * device's zone when the read names none, and asks the server otherwise.
 */

let server: FreshServer;
let working: MarfaClient;
let minter: MarfaClient;
let counter = 0;

beforeAll(async () => {
  server = await bootFreshServer("device-table-groups", QUIET_SCHEDULE);
  ({ working } = clientsFor(server));
  minter = await everythingClient(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

const SPEND = {
  columns: {
    category: { type: "string", adds_up: "count" },
    amount: { type: "number", adds_up: "sum" },
    units: { type: "integer", adds_up: "max" },
    spent_at: { type: "datetime", adds_up: "min" },
    paid: { type: "boolean" },
    receipt: { type: "item" },
  },
};

async function budgetType(): Promise<string> {
  counter += 1;
  const id = `user.table-groups-${String(counter)}`;
  const made = await working.registerType({
    id,
    fields: { title: { type: "string" } },
    tables: { spend: SPEND },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function itemOf(
  type: string,
  title = "Household budget",
): Promise<string> {
  const made = await working.createItem({
    type,
    properties: { title },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function write(
  item: string,
  rows: Record<string, unknown>[],
): Promise<void> {
  for (let at = 0; at < rows.length; at += 1000) {
    const operations = rows
      .slice(at, at + 1000)
      .map((values) => ({ op: "put", values }));
    const answer = await working.writeRows(item, "spend", { operations });
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  }
}

interface Groups {
  row_count: number;
  totals: Record<string, unknown>;
  groups: { key: unknown; row_count: number; groups?: unknown[] }[];
}

type Grouping = { by: string; bucket?: string };

interface Asked {
  group: Grouping[];
  filter?: string;
  time_zone?: string;
}

async function serverGroups(
  item: string,
  asked: Asked,
  client = working,
): Promise<{ status: number; data: Groups; raw: unknown }> {
  const answer = await client.rowGroups(item, "spend", asked as never);
  return {
    status: answer.status,
    data: answer.data as unknown as Groups,
    raw: answer.error,
  };
}

function flags(asked: Asked): string[] {
  return [
    ...asked.group.flatMap(({ by, bucket }) => [
      "--group",
      bucket === undefined ? by : `${by}:${bucket}`,
    ]),
    ...(asked.filter === undefined ? [] : ["--filter", asked.filter]),
    ...(asked.time_zone === undefined ? [] : ["--time-zone", asked.time_zone]),
  ];
}

function deviceGroups(
  device: CliDevice,
  item: string,
  asked: Asked,
): Promise<Outcome<Groups & { held: boolean }>> {
  return device.tableRead<Groups>(["groups", item, "spend", ...flags(asked)]);
}

function deviceFor(
  label: string,
  { key = server.workingKey, timeZone = "UTC" } = {},
): CliDevice {
  counter += 1;
  return new CliDevice({
    binary: requireBinary(),
    store: newStore(`table-groups-${label}-${String(counter)}`),
    url: server.apiUrl,
    key,
    timeZone,
  });
}

async function holding(
  type: string,
  label: string,
  options: { key?: string; timeZone?: string } = {},
): Promise<CliDevice> {
  const device = deviceFor(label, options);
  value(await device.hydrate([type], "library"));
  value(await device.holdTable(type, "spend"));
  return device;
}

async function keyFor(types: Record<string, string>): Promise<string> {
  counter += 1;
  const minted = await minter.createKey({
    label: `table-groups-${String(counter)}`,
    source: `table-groups-${String(counter)}`,
    type_permissions: types,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return minted.data.key;
}

const BUDGET_ROWS = (receipt: string): Record<string, unknown>[] => [
  {
    category: "Groceries",
    amount: 42.5,
    units: 3,
    spent_at: "2026-10-31T23:30:00Z",
    paid: true,
    receipt,
  },
  {
    category: "Groceries",
    amount: 1,
    units: 1,
    spent_at: "2026-11-02T08:00:00Z",
    paid: false,
  },
  {
    category: "Groceries",
    amount: 1.0,
    units: 2,
    spent_at: "2026-11-02T09:00:00Z",
    paid: true,
  },
  {
    category: "Rent",
    amount: 950,
    units: 1,
    spent_at: "2026-11-01T00:00:00Z",
    paid: true,
    receipt,
  },
  {
    category: "Rent",
    amount: 950,
    units: 1,
    spent_at: "2026-12-01T00:00:00Z",
    paid: false,
  },
  {
    category: "Transport",
    amount: 0.1,
    units: 4,
    spent_at: "2026-11-30T23:59:59Z",
  },
  {
    category: "Transport",
    amount: 0.2,
    units: 5,
    spent_at: "2026-11-15T12:00:00Z",
    paid: true,
  },
  { amount: 12.25, spent_at: "2026-11-09T10:00:00Z", paid: false },
  { category: "Éclairs", amount: 3.75 },
  {
    category: "eggs",
    amount: -2,
    units: 0,
    spent_at: "2026-11-10T10:00:00Z",
    paid: true,
  },
];

const ASKED: Asked[] = [
  { group: [{ by: "values.category" }] },
  { group: [{ by: "values.amount" }] },
  { group: [{ by: "values.paid" }, { by: "values.category" }] },
  { group: [{ by: "values.spent_at", bucket: "month" }], time_zone: "UTC" },
  {
    group: [{ by: "values.spent_at", bucket: "day" }],
    time_zone: "Pacific/Auckland",
  },
  {
    group: [
      { by: "values.category" },
      { by: "values.spent_at", bucket: "week" },
    ],
    time_zone: "America/Los_Angeles",
  },
  { group: [{ by: "values.spent_at", bucket: "year" }], time_zone: "UTC" },
  { group: [{ by: "values.receipt" }] },
  {
    group: [{ by: "values.units" }],
    filter: "values.amount gt 1",
  },
];

describe("totals by group on a device", () => {
  it("groups a table it holds whole from the copy as the server groups it", async () => {
    const type = await budgetType();
    const receipt = await itemOf("core.note", "Receipt");
    const item = await itemOf(type);
    await write(item, BUDGET_ROWS(receipt));
    const device = await holding(type, "whole");
    for (const asked of ASKED) {
      const remote = await serverGroups(item, asked);
      expect(remote.status, JSON.stringify(remote.raw)).toBe(200);
      const local = value(await deviceGroups(device, item, asked));
      expect(local, JSON.stringify(asked)).toEqual({
        ...remote.data,
        held: true,
      });
    }

    // The receipt's ID is a key where the key reads notes, and null where it does not.
    const byReceipt = { group: [{ by: "values.receipt" }] };
    const owner = value(await deviceGroups(device, item, byReceipt));
    expect(owner.groups.map((group) => group.key)).toEqual([receipt, null]);
    const narrow = await keyFor({ [type]: "read" });
    const withheld = await holding(type, "withheld", { key: narrow });
    const narrowClient = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: narrow,
    });
    const remote = await serverGroups(item, byReceipt, narrowClient);
    expect(remote.status, JSON.stringify(remote.raw)).toBe(200);
    const local = value(await deviceGroups(withheld, item, byReceipt));
    expect(local).toEqual({ ...remote.data, held: true });
    expect(local.groups).toEqual([
      expect.objectContaining({ key: null, row_count: 10 }),
    ]);
  });

  it("groups a table past the cap through the server", async () => {
    const type = await budgetType();
    const item = await itemOf(type);
    await write(
      item,
      Array.from({ length: 100_001 }, (_, row) => ({
        category: `Line ${String(row % 7)}`,
        units: row,
      })),
    );
    const device = await holding(type, "cap");
    const asked = {
      group: [{ by: "values.category" }],
      filter: "values.units lt 70",
    };
    const remote = await serverGroups(item, asked);
    expect(remote.status, JSON.stringify(remote.raw)).toBe(200);
    expect(remote.data.groups).toHaveLength(7);
    const local = value(await deviceGroups(device, item, asked));
    expect(local).toEqual({ ...remote.data, held: false });

    // The whole table is past the server's limit, and the device carries its refusal.
    const whole = await deviceGroups(device, item, {
      group: [{ by: "values.category" }],
    });
    expect(whole.ok).toBe(false);
    if (!whole.ok) {
      expect(whole.refusal.server?.status, whole.refusal.raw).toBe(400);
      expect(whole.refusal.raw).toContain("filter");
    }
  }, 180_000);

  it("groups the rows a waiting write leaves", async () => {
    const type = await budgetType();
    const item = await itemOf(type);
    const [rent, food] = [uuidv7(), uuidv7()];
    const put = await working.writeRows(item, "spend", {
      operations: [
        { op: "put", id: rent, values: { category: "Rent", amount: 950 } },
        { op: "put", id: food, values: { category: "Groceries", amount: 20 } },
      ],
    });
    expect(put.status, JSON.stringify(put.error)).toBe(200);
    const device = await holding(type, "unsent");
    const asked = { group: [{ by: "values.category" }] };
    value(
      await device.writeRows(item, "spend", [
        { op: "patch", id: food, values: { amount: 25.5 } },
        { op: "delete", id: rent },
        { op: "put", values: { category: "Transport", amount: 3 } },
      ]),
    );
    const before = await serverGroups(item, asked);
    expect(before.data.groups.map((group) => group.key)).toEqual([
      "Groceries",
      "Rent",
    ]);
    const local = value(await deviceGroups(device, item, asked));
    expect(local.held).toBe(true);
    expect(local.row_count).toBe(2);
    expect(local.totals).toEqual({
      category: { count: 2 },
      amount: { sum: 28.5 },
      units: { max: null },
      spent_at: { min: null },
    });
    expect(local.groups.map((group) => [group.key, group.row_count])).toEqual([
      ["Groceries", 1],
      ["Transport", 1],
    ]);

    value(await device.drain());
    const after = await serverGroups(item, asked);
    expect({ ...after.data, held: true }).toEqual(local);
  });

  it("buckets a datetime in the device's time zone when the read names none", async () => {
    const type = await budgetType();
    const item = await itemOf(type);
    await write(item, [
      { category: "Rent", spent_at: "2026-10-31T12:30:00Z" },
      { category: "Rent", spent_at: "2026-11-30T12:30:00Z" },
    ]);
    const byMonth = { group: [{ by: "values.spent_at", bucket: "month" }] };
    const auckland = await serverGroups(item, {
      ...byMonth,
      time_zone: "Pacific/Auckland",
    });
    const utc = await serverGroups(item, byMonth);
    expect(auckland.data.groups.map((group) => group.key)).toEqual([
      "2026-11-01",
      "2026-12-01",
    ]);
    expect(utc.data.groups.map((group) => group.key)).toEqual([
      "2026-10-01",
      "2026-11-01",
    ]);

    const held = await holding(type, "zone-held", {
      timeZone: "Pacific/Auckland",
    });
    expect(value(await deviceGroups(held, item, byMonth))).toEqual({
      ...auckland.data,
      held: true,
    });
    const online = deviceFor("zone-online", { timeZone: "Pacific/Auckland" });
    value(await online.hydrate([type], "library"));
    expect(value(await deviceGroups(online, item, byMonth))).toEqual({
      ...auckland.data,
      held: false,
    });
    expect(
      value(await deviceGroups(held, item, { ...byMonth, time_zone: "UTC" })),
    ).toEqual({ ...utc.data, held: true });
  });

  it("refuses from the copy what the server refuses", async () => {
    const type = await budgetType();
    const item = await itemOf(type);
    await write(item, [{ category: "Rent", amount: 950 }]);
    const device = await holding(type, "refused");
    const refused: [string, Asked][] = [
      ["group.0.by", { group: [{ by: "values.nothing" }] }],
      ["group.0.by", { group: [{ by: "title" }] }],
      [
        "group.0.bucket",
        { group: [{ by: "values.category", bucket: "week" }] },
      ],
      [
        "group.0.bucket",
        { group: [{ by: "values.spent_at", bucket: "hour" }] },
      ],
      [
        "group",
        {
          group: [
            { by: "values.category" },
            { by: "values.amount" },
            { by: "values.paid" },
          ],
        },
      ],
      [
        "time_zone",
        { group: [{ by: "values.category" }], time_zone: "Mars/Olympus" },
      ],
      [
        "filter",
        { group: [{ by: "values.category" }], filter: "values.nothing eq 1" },
      ],
    ];
    const tooMany = await budgetType();
    const many = await itemOf(tooMany);
    await write(
      many,
      Array.from({ length: 1001 }, (_, row) => ({ units: row })),
    );
    const manyDevice = await holding(tooMany, "too-many");
    // A witness: 1000 groups are answered, from the copy as from the server.
    const thousand = {
      group: [{ by: "values.units" }],
      filter: "values.units lt 1000",
    };
    expect((await serverGroups(many, thousand)).data.groups).toHaveLength(1000);
    expect(value(await deviceGroups(manyDevice, many, thousand)).held).toBe(
      true,
    );

    const cases: [string, CliDevice, string, Asked][] = [
      ...refused.map(
        ([field, asked]) =>
          [field, device, item, asked] as [string, CliDevice, string, Asked],
      ),
      ["group", manyDevice, many, { group: [{ by: "values.units" }] }],
    ];
    for (const [field, on, target, asked] of cases) {
      const remote = await serverGroups(target, asked);
      expect(remote.status, JSON.stringify(asked)).toBe(400);
      expect(JSON.stringify(remote.raw)).toContain(`"${field}"`);
      const local = await deviceGroups(on, target, asked);
      expect(local.ok, JSON.stringify(asked)).toBe(false);
      if (!local.ok) {
        expect(local.refusal.code, local.refusal.raw).toBe("validation");
        expect(local.refusal.server, local.refusal.raw).toBeNull();
        expect(local.refusal.raw).toContain("validation_error");
        expect(local.refusal.raw).toContain(`): ${field}: `);
      }
    }
  });
});
