import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Item, Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor } from "../../utils/own-blob-server.js";
import { requireBinary } from "./harness.js";

let server: FreshServer;
let working: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("device-own-order");
  ({ working } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

interface Page {
  data: { values: Record<string, unknown> }[];
}

async function names(device: CliDevice, item: string) {
  const page = value(await device.tableRead<Page>(["list", item, "table"]));
  expect(page.held, "the page came from the copy").toBe(true);
  return page.data.map((row) => row.values.name);
}

async function held(device: CliDevice, id: string): Promise<Item> {
  return value(await device.get(id));
}

describe("an item's own table in a working copy", () => {
  it("reads an item's own table from the copy in the order it names, as it changes, offline too", async () => {
    const columns = { name: { type: "string" }, rank: { type: "string" } };
    const made = await working.createItem({
      type: "core.table",
      properties: { title: "Ranked", columns, order: "rank" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    const written = await working.writeRows(id, "table", {
      operations: [
        { op: "put", values: { name: "c", rank: "a1" } },
        { op: "put", values: { name: "a", rank: "a2" } },
        { op: "put", values: { name: "b", rank: "Zz" } },
      ],
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);

    const device = new CliDevice({
      binary: requireBinary(),
      store: newStore("own-order"),
      url: server.apiUrl,
      key: server.workingKey,
    });
    value(await device.hydrate(["core.table"], "library"));
    value(await device.holdTable("core.table", "table"));
    expect(await names(device, id)).toEqual(["b", "c", "a"]);

    const change = async (properties: Record<string, unknown>) =>
      device.update(id, {
        properties,
        version: (await held(device, id)).version,
      });
    value(await change({ order: "name" }));
    expect(await names(device, id)).toEqual(["a", "b", "c"]);
    value(
      await device.update(id, {
        properties: {},
        clear: ["order"],
        version: (await held(device, id)).version,
      }),
    );
    expect(await names(device, id)).toEqual(["c", "a", "b"]);

    const refused = await change({ order: "gone" });
    expect(refused.ok, JSON.stringify(refused)).toBe(false);
    expect((await held(device, id)).properties).not.toHaveProperty("order");

    value(await change({ order: "rank" }));
    value(await device.drain());
    value(await device.catchUp());
    expect(await names(device, id)).toEqual(["b", "c", "a"]);
    const served = await working.listRows(id, "table");
    expect(served.data.data.map((row) => row.values.name)).toEqual([
      "b",
      "c",
      "a",
    ]);
  });

  it("reads the rows of a stored order that names no column as they were made", async () => {
    const type = "user.stray";
    const columns = { name: { type: "string" }, rank: { type: "string" } };
    expect(
      (
        await working.registerType({
          id: type,
          fields: { title: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    const made = await working.createItem({
      type,
      properties: { title: "Stray", columns, order: "gone" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    // A forced delete keeps the item, and the type comes back under `core.table`.
    expect((await working.deleteType(type, true)).status).toBe(200);
    const placed = await working.registerType({
      id: type,
      parent: "core.table",
      fields: { owner: { type: "string" } },
    });
    expect(placed.status, JSON.stringify(placed.error)).toBe(201);
    const written = await working.writeRows(id, "table", {
      operations: [
        { op: "put", values: { name: "second", rank: "b" } },
        { op: "put", values: { name: "first", rank: "a" } },
      ],
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);

    const device = new CliDevice({
      binary: requireBinary(),
      store: newStore("own-order-stray"),
      url: server.apiUrl,
      key: server.workingKey,
    });
    value(await device.hydrate([type], "library"));
    value(await device.holdTable(type, "table"));
    expect((await held(device, id)).properties.order).toBe("gone");
    expect(await names(device, id)).toEqual(["second", "first"]);
    // The witness: an order that names a column reads the other way.
    value(
      await device.update(id, {
        properties: { order: "rank" },
        version: (await held(device, id)).version,
      }),
    );
    expect(await names(device, id)).toEqual(["first", "second"]);
  });
});
