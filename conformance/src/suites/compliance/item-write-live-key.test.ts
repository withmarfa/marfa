import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import { generateId } from "../../generators/items.js";

// A server of its own: `hold:write` holds a write after admission and before its transaction, so each case changes the key meanwhile.
let server: FreshServer;
let admin: MarfaClient;
let serial = 0;

beforeAll(async () => {
  server = await bootFreshServer("item-write-live-key", DISK_ONLY);
  admin = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}, FRESH_SERVER_TIMEOUT_MS);
afterEach(async () => {
  await server.clearFault();
});
afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Writer {
  id: string;
  client: MarfaClient;
}

async function writer(): Promise<Writer> {
  serial += 1;
  const source = `live-key-${String(serial)}`;
  const minted = await admin.createKey({
    label: source,
    source,
    permissions: ["items.purge"],
    type_permissions: { "core.note": "write" },
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return {
    id: minted.data.id,
    client: new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key,
    }),
  };
}

async function note(body: string) {
  const made = await admin.createItem({
    type: "core.note",
    properties: { body },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item;
}

interface Door {
  action: string;
  prepare: (key: MarfaClient) => Promise<{
    send: () => Promise<ApiResponse<unknown>>;
    written: () => Promise<boolean>;
  }>;
}

const bodyOf = async (id: string): Promise<unknown> => {
  const read = await admin.getItem(id);
  return read.status === 200 ? read.data.item.properties.body : undefined;
};
const binned = async (id: string): Promise<boolean> => {
  const listed = await admin.listItems({ state: "trashed", limit: 100 });
  return listed.data.data.some((item) => item.id === id);
};
const readable = async (id: string): Promise<boolean> =>
  (await admin.getItem(id)).ok;

const create: Door = {
  action: "item.create",
  prepare: (key) => {
    const id = generateId();
    return Promise.resolve({
      send: () =>
        key.createItem({
          id,
          type: "core.note",
          properties: { body: "created" },
        }),
      written: async () => (await bodyOf(id)) === "created",
    });
  },
};
const update: Door = {
  action: "item.update",
  prepare: async (key) => {
    const item = await note("before");
    return {
      send: () =>
        key.updateItem(item.id, {
          version: item.version,
          properties: { body: "after" },
        }),
      written: async () => (await bodyOf(item.id)) === "after",
    };
  },
};
const remove: Door = {
  action: "item.delete",
  prepare: async (key) => {
    const item = await note("before");
    return {
      send: () => key.deleteItem(item.id),
      written: () => binned(item.id),
    };
  },
};
const purge: Door = {
  action: "item.purge",
  prepare: async (key) => {
    const item = await note("before");
    expect((await admin.deleteItem(item.id)).status).toBe(200);
    return {
      send: () => key.purgeItem(item.id),
      written: async () => !(await binned(item.id)),
    };
  },
};
const restore: Door = {
  action: "item.restore",
  prepare: async (key) => {
    const item = await note("before");
    expect((await admin.deleteItem(item.id)).status).toBe(200);
    return {
      send: () => key.restoreItem(item.id),
      written: () => readable(item.id),
    };
  },
};
const transition: Door = {
  action: "item.transition",
  prepare: async (key) => {
    const item = await note("before");
    return {
      send: () => key.transitionItem(item.id, "archived"),
      written: async () =>
        (await admin.getItem(item.id)).data.item.state === "archived",
    };
  },
};
const bulk = (atomic: boolean): Door => ({
  action: "items.bulk",
  prepare: (key) => {
    const id = generateId();
    return Promise.resolve({
      send: () =>
        key.bulkItems({
          atomic,
          items: [{ id, type: "core.note", properties: { body: "bulk" } }],
        }),
      written: async () => (await bodyOf(id)) === "bulk",
    });
  },
});

type Change = (key: Writer) => Promise<void>;
const narrow: Change = async (key) => {
  const changed = await admin.updateKey(key.id, {
    type_permissions: { "core.note": "read" },
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
};
const hide: Change = async (key) => {
  const changed = await admin.updateKey(key.id, {
    type_permissions: { "core.task": "read" },
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
};
const revoke: Change = async (key) => {
  const revoked = await admin.revokeKey(key.id);
  expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
};

async function held(door: Door, change: Change | null, signal: AbortSignal) {
  const key = await writer();
  const { send, written } = await door.prepare(key.client);
  await server.setFault(`hold:write=${door.action}@1`);
  const pending = send();
  await server.waitForHold("hold:write", signal);
  if (change) await change(key);
  await server.clearFault("hold:write");
  return { answer: await pending, written };
}

async function refusedAfter(
  door: Door,
  change: Change,
  signal: AbortSignal,
  status: number,
  code: string,
  detailsCode?: string,
): Promise<void> {
  const witness = await held(door, null, signal);
  expect(
    witness.answer.status,
    JSON.stringify(witness.answer.error),
  ).toBeLessThan(300);
  expect(await witness.written(), "the witness write did not land").toBe(true);

  const refused = await held(door, change, signal);
  expect(refused.answer.status).toBe(status);
  expect(refused.answer.error?.error.code).toBe(code);
  if (detailsCode !== undefined) {
    const details = refused.answer.error?.error.details as
      { code?: string } | undefined;
    expect(details?.code).toBe(detailsCode);
  }
  expect(await refused.written()).toBe(false);
}

const NARROWED = [403, "type_not_permitted"] as const;
const ROLLED_BACK = [
  403,
  "bulk_atomic_rollback",
  "type_not_permitted",
] as const;
const REVOKED = [401, "unauthorized"] as const;
const HIDDEN = [404, "item_not_found"] as const;

it("refuses a create 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(create, narrow, signal, ...NARROWED);
});

it("refuses an update 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(update, narrow, signal, ...NARROWED);
});

it("refuses a delete 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(remove, narrow, signal, ...NARROWED);
});

it("refuses a purge 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(purge, narrow, signal, ...NARROWED);
});

it("refuses a restore 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(restore, narrow, signal, ...NARROWED);
});

it("refuses a transition 403 type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(transition, narrow, signal, ...NARROWED);
});

it("refuses an atomic bulk page 403 bulk_atomic_rollback with type_not_permitted in details.code when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  await refusedAfter(bulk(true), narrow, signal, ...ROLLED_BACK);
});

it("errors a best-effort bulk entry type_not_permitted when its key is narrowed to read after the write is held", async ({
  signal,
}) => {
  const door = bulk(false);
  const witness = await held(door, null, signal);
  expect(witness.answer.status).toBe(200);
  expect(await witness.written(), "the witness write did not land").toBe(true);

  const refused = await held(door, narrow, signal);
  expect(refused.answer.status).toBe(200);
  const { results } = refused.answer.data as {
    results: { outcome: string; error?: { code: string } }[];
  };
  expect(results[0]?.outcome).toBe("errored");
  expect(results[0]?.error?.code).toBe("type_not_permitted");
  expect(await refused.written()).toBe(false);
});

it("refuses an update 404 item_not_found when its key loses read on the item's type after the write is held", async ({
  signal,
}) => {
  await refusedAfter(update, hide, signal, ...HIDDEN);
});

it("refuses a delete 404 item_not_found when its key loses read on the item's type after the write is held", async ({
  signal,
}) => {
  await refusedAfter(remove, hide, signal, ...HIDDEN);
});

it("refuses a purge 404 item_not_found when its key loses read on the item's type after the write is held", async ({
  signal,
}) => {
  await refusedAfter(purge, hide, signal, ...HIDDEN);
});

it("refuses a restore 404 item_not_found when its key loses read on the item's type after the write is held", async ({
  signal,
}) => {
  await refusedAfter(restore, hide, signal, ...HIDDEN);
});

it("refuses a transition 404 item_not_found when its key loses read on the item's type after the write is held", async ({
  signal,
}) => {
  await refusedAfter(transition, hide, signal, ...HIDDEN);
});

it("refuses a create 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(create, revoke, signal, ...REVOKED);
});

it("refuses an update 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(update, revoke, signal, ...REVOKED);
});

it("refuses a delete 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(remove, revoke, signal, ...REVOKED);
});

it("refuses a purge 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(purge, revoke, signal, ...REVOKED);
});

it("refuses a restore 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(restore, revoke, signal, ...REVOKED);
});

it("refuses a transition 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(transition, revoke, signal, ...REVOKED);
});

it("refuses an atomic bulk page 401 when its key is revoked after the write is held", async ({
  signal,
}) => {
  await refusedAfter(bulk(true), revoke, signal, ...REVOKED);
});

it("refuses a best-effort bulk page 401 when its key is revoked before it is written", async ({
  signal,
}) => {
  await refusedAfter(bulk(false), revoke, signal, ...REVOKED);
});
