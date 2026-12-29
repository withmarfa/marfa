import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  copySteps,
  expired,
  keptBlocked,
  made,
  note,
  put,
  queue,
  sent,
  serverSteps,
  TIMEOUT,
  title,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

const TABLES = {
  steps: {
    columns: { count: { type: "integer" }, note: { type: "string" } },
  },
};

function definition(id: string, tables: object | undefined): never {
  const fields = { title: { type: "string" } };
  return { id, fields, ...(tables && { tables }) } as never;
}

async function register(
  client: MarfaClient,
  id: string,
  tables?: object,
): Promise<void> {
  const answered = await client.registerType(definition(id, tables));
  expect(answered.status, JSON.stringify(answered.error)).toBe(201);
}

async function declare(
  client: MarfaClient,
  id: string,
  tables?: object,
): Promise<void> {
  const answered = await client.replaceType(id, definition(id, tables), true);
  expect(answered.status, JSON.stringify(answered.error)).toBe(200);
}

async function narrow(
  w: World,
  key: string,
  type_permissions: Record<string, string>,
): Promise<void> {
  const baseUrl = w.upstream();
  const held = await new MarfaClient({ baseUrl, apiKey: key }).getCurrentKey();
  expect(held.ok, JSON.stringify(held.error)).toBe(true);
  const owner = new MarfaClient({ baseUrl, controlSocket: w.socket() });
  const narrowed = await owner.updateKey(held.data.id, { type_permissions });
  expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
}

/** Releases every kept write and drains, and answers the writes that still wait. */
async function released(w: World): Promise<unknown[]> {
  value(await w.device.release({ reason: "server_restored" }));
  value(await w.device.drain());
  return (await queue(w.device))
    .filter((one) => one.verdict !== "accepted")
    .map((one) => [one.kind, one.reason]);
}

describe("a server restored to before a type gained a table this device wrote to", () => {
  it.each([
    ["an event showed the write and the table is back first", "catch up"],
    ["an event showed the write and a held stream finds the restore", "follow"],
    ["no event showed the write and the tables fill first", "fill"],
  ])(
    "keeps the rows of the table where %s",
    async (_, how) => {
      const label = `table-gained-${how.replace(" ", "-")}`;
      const w = await world(label);
      const type = `user.${label}`;
      await register(w.client(), type);
      const slice = [type, "core.note"];
      const made = await w.client().createItem({
        type,
        tier: "library",
        properties: { title: "Steps" },
      } as never);
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const item = made.data.item.id;
      value(await w.device.hydrate(slice, "library"));
      const image = await w.image();

      await declare(w.client(), type, TABLES);
      value(await w.device.catchUp());
      value(await w.device.holdTable(type, "steps"));
      const [mine, theirs] = [uuidv7(), uuidv7()] as const;
      const written = await w
        .client()
        .writeRows(item, "steps", { operations: [put(theirs, 2)] });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      value(await w.device.catchUp());
      value(await w.device.writeRows(item, "steps", [put(mine, 1)]));
      expect((await sent(w.device)).answered).toBe(1);
      if (how !== "fill") value(await w.device.catchUp());
      const rows = { [mine]: 1, [theirs]: 2 };
      expect(await copySteps(w.device, item)).toEqual(rows);

      await w.restore(image);
      if (how === "fill") {
        // The copy takes the restored server's catalog, and no stream says it was restored.
        w.answerInstead((_method, path) =>
          path === "/events" ? { status: 503, body: {} } : undefined,
        );
        expect(expired(await w.device.catchUp())).not.toBe("copy_expired");
        w.answerInstead(() => undefined);
        value(await w.device.fillTables());
      }
      const found =
        how === "follow" ? await w.device.follow(5) : await w.device.catchUp();
      expect(expired(found)).toBe("copy_expired");
      if (how !== "catch up") {
        value(await w.device.hydrate(slice, "library"));
        value(await w.device.catchUp());
        // Released while the server has no such table, or one without the column, the rows wait for the person again.
        for (const columns of [undefined, { note: { type: "string" } }]) {
          if (columns) await declare(w.client(), type, { steps: { columns } });
          expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
          expect(await released(w)).toEqual([
            ["write_rows", "server_restored"],
          ]);
        }
      }
      await declare(w.client(), type, TABLES);
      value(await w.device.hydrate(slice, "library"));
      value(await w.device.catchUp());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      expect(await copySteps(w.device, item)).toEqual(rows);
      expect(await serverSteps(w.client(), item)).toEqual({});

      expect(await released(w)).toEqual([]);
      expect(await serverSteps(w.client(), item)).toEqual(rows);
    },
    TIMEOUT,
  );
});

describe("a server restored to before an item had the type that declares a table", () => {
  it(
    "keeps the row this device wrote to the table of an item it had moved to the type",
    async () => {
      const w = await world("table-retyped");
      const type = "user.table-retyped";
      await register(w.client(), type, TABLES);
      const slice = [type, "core.note"];
      value(await w.device.hydrate(slice, "library"));
      value(await w.device.holdTable(type, "steps"));
      const { id, version } = await note(w.client(), "a note before");
      value(await w.device.catchUp());
      const image = await w.image();
      value(await w.device.update(id, { type, properties: {}, version }));
      expect((await sent(w.device)).answered).toBe(1);
      if (!(await w.device.catchUp()).ok)
        value(await w.device.hydrate(slice, "library"));
      const row = uuidv7();
      value(await w.device.writeRows(id, "steps", [put(row, 1)]));
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(slice, "library"));
      value(await w.device.catchUp());
      expect(await keptBlocked(w.device)).toEqual([
        ["update_item", id],
        ["write_rows", id],
      ]);
      expect(await released(w)).toEqual([]);
      expect(await serverSteps(w.client(), id)).toEqual({ [row]: 1 });
    },
    TIMEOUT,
  );
});

describe("a server restored to before a type and an edge type were registered", () => {
  it.each([
    ["every type", ["*"], ["*"]],
    ["types named one by one", undefined, ["core.note"]],
  ])(
    "keeps an item of the type, its edit, its link and its rows, that no event showed, in a slice of %s",
    async (_, before, after) => {
      const label = `type-gained-${before === undefined ? "named" : "every"}`;
      const w = await world(label);
      const type = `user.${label}`;
      const linkType = `x-${label}`;
      const link = async () => {
        const answered = await w.client().registerEdgeType({
          id: linkType,
          label: "Linked",
          reverse_name: `${linkType}-by`,
          cardinality: "many-to-many",
        } as never);
        expect(answered.status, JSON.stringify(answered.error)).toBe(201);
      };
      const image = await w.image();
      await register(w.client(), type, TABLES);
      await link();
      const slice = before ?? [type, "core.note"];
      value(await w.device.hydrate(slice, "library"));
      value(await w.device.holdTable(type, "steps"));

      const mine = value(
        await w.device.create({ type, properties: { title: "first" } }),
      ).item_id as string;
      const beside = await made(w.device, "beside it");
      expect((await sent(w.device)).answered).toBe(2);
      const { version } = value(await w.device.get(mine));
      value(
        await w.device.update(mine, {
          properties: { title: "edited" },
          version,
        }),
      );
      value(
        await w.device.createEdge({
          source: mine,
          target: beside,
          type: linkType,
        }),
      );
      const row = uuidv7();
      value(await w.device.writeRows(mine, "steps", [put(row, 7)]));
      expect((await sent(w.device)).answered).toBe(3);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(after, "library"));
      const kinds = (await keptBlocked(w.device)).map(([kind]) => kind);
      expect(kinds).toEqual([
        "create_edge",
        "create_item",
        "create_item",
        "write_rows",
      ]);

      // Each waits until the server has what it names, and what hangs on it waits with it.
      expect(await released(w)).toEqual([
        ["create_item", "server_restored"],
        ["create_edge", "awaiting_dependency"],
        ["write_rows", "awaiting_dependency"],
      ]);
      await register(w.client(), type, TABLES);
      value(await w.device.hydrate(slice, "library"));
      expect(await released(w)).toEqual([["create_edge", "server_restored"]]);
      await link();
      value(await w.device.hydrate(slice, "library"));
      expect(await released(w)).toEqual([]);

      expect(await title(w.client(), mine)).toBe("edited");
      expect(await serverSteps(w.client(), mine)).toEqual({ [row]: 7 });
      const links = await w.client().listItemEdges(mine);
      expect(links.data.data.map((edge) => edge.to_id)).toEqual([beside]);
      value(await w.device.catchUp());
      expect(await copySteps(w.device, mine)).toEqual({ [row]: 7 });
    },
    TIMEOUT,
  );
});

// The witness of each absence is above: the same writes, on a server that is restored, are offered back.
describe("a server never restored, whose owner removed what this device wrote to", () => {
  it(
    "removes the rows of a table its type stops declaring, whether an event had shown them or not, and queues nothing then or once the table is back",
    async () => {
      for (const how of ["catches up", "hydrates first"]) {
        for (const shown of [true, false]) {
          const label = `table-removed-${how.split(" ")[0] ?? ""}-${String(shown)}`;
          const w = await world(label);
          const type = `user.${label}`;
          await register(w.client(), type, TABLES);
          const slice = [type, "core.note"];
          value(await w.device.hydrate(slice, "library"));
          value(await w.device.holdTable(type, "steps"));
          const item = value(
            await w.device.create({ type, properties: { title: "kept" } }),
          ).item_id as string;
          await sent(w.device);
          value(await w.device.catchUp());
          const row = uuidv7();
          value(await w.device.writeRows(item, "steps", [put(row, 1)]));
          await sent(w.device);
          if (shown) value(await w.device.catchUp());
          expect(await copySteps(w.device, item)).toEqual({ [row]: 1 });

          await declare(w.client(), type);
          const wider = [...slice, "core.task"];
          if (how === "hydrates first")
            value(await w.device.hydrate(wider, "library"));
          value(await w.device.catchUp());
          expect(await queue(w.device), label).toEqual([]);
          expect(value(await w.device.heldTables()).tables).toEqual([]);

          await declare(w.client(), type, TABLES);
          value(await w.device.hydrate(slice, "library"));
          value(await w.device.catchUp());
          expect(await queue(w.device), label).toEqual([]);
        }
      }
    },
    TIMEOUT * 4,
  );

  it(
    "queues nothing of an item whose type the owner deleted, or deleted as they took it from the key",
    async () => {
      for (const narrowed of [false, true]) {
        const label = `type-deleted-${String(narrowed)}`;
        const w = await world(label);
        const type = `user.${label}`;
        await register(w.client(), type, TABLES);
        const key = await w.keyFor({ [type]: "write", "core.note": "write" });
        const device = w.deviceWith(key, `${label}-device`);
        value(await device.hydrate([type, "core.note"], "library"));
        value(await device.holdTable(type, "steps"));
        const item = value(
          await device.create({ type, properties: { title: "kept" } }),
        ).item_id as string;
        expect((await sent(device)).answered).toBe(1);
        value(await device.writeRows(item, "steps", [put(uuidv7(), 1)]));
        expect((await sent(device)).answered).toBe(1);

        if (narrowed) await narrow(w, key, { "core.note": "write" });
        expect((await w.client().deleteType(type, true)).status).toBe(200);
        expect(expired(await device.catchUp())).toBe("copy_expired");
        value(await device.hydrate(["core.note"], "library"));
        value(await device.catchUp());
        expect(await queue(device), label).toEqual([]);
        expect(await title(w.client(), item)).toBe("kept");
      }
    },
    TIMEOUT * 2,
  );
});
