import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { ApiKeyRequest } from "../../client/types.js";
import { connectorOn } from "../../utils/registered-connector.js";
import {
  connectorKey,
  fresh,
  installed,
  local,
  mint,
  onTickets,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { callTool, connectMcp, toolResult } from "../../utils/mcp.js";
import { HOUR_MS } from "../../utils/moved-clock.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

/**
 * Whether the catalog says a person can create items of a type
 * (`types/creatable-listed`). Its own server, since any live registration
 * whose key writes a type changes the answer for every credential.
 */
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("type-creatable");
  owner = (
    await mint(
      server,
      "creatable-owner",
      ["schema.write", "connectors.manage", "keys.manage"],
      { "*": "write" },
      { metadata_permissions: { "*": "write" } },
    )
  ).client;
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function registered(): Promise<string> {
  const id = `user.creatable${fresh()}`;
  const answer = await owner.registerType({
    id,
    fields: { title: { type: "string" } },
  });
  expect(answer.status, JSON.stringify(answer.error)).toBe(201);
  return id;
}

/** A connector's key writing `types` and its plugin's own type, unregistered. */
async function connector(
  types: string[],
  extra: Partial<ApiKeyRequest> = {},
): Promise<{ id: string; client: MarfaClient }> {
  const held = await connectorOn(server, `creatable-${fresh()}`, {
    register: false,
    keyChanges: {
      type_permissions: Object.fromEntries(
        types.map((type) => [type, "write"]),
      ),
      ...extra,
    },
  });
  return { id: held.keyId, client: held.client };
}

async function declare(by: MarfaClient, readOnlyTypes: string[]) {
  const answer = await by.registerConnector({
    name: "creatable",
    read_only_types: readOnlyTypes,
  });
  expect([200, 201], JSON.stringify(answer.error)).toContain(answer.status);
}

/** What both reads of the registry answer for the type, which must agree. */
async function creatable(id: string, by: MarfaClient = owner) {
  const one = await by.getType(id);
  expect(one.status, JSON.stringify(one.error)).toBe(200);
  await expectMatchesSchema("GET", "/types/{id}", 200, one.data);
  const all = await by.listTypes();
  expect(all.status, JSON.stringify(all.error)).toBe(200);
  const listed = all.data.data.find((type) => type.id === id);
  expect(listed?.creatable).toBe(one.data.creatable);
  return one.data.creatable;
}

describe("creatable", () => {
  it("answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes", async () => {
    const type = await registered();
    const key = await connector([type, "core.note"]);
    const stranger = (
      await mint(server, `creatable-stranger-${fresh()}`, [], {
        "core.task": "read",
      })
    ).client;
    // The witness: the same type before any registration.
    expect(await creatable(type)).toBe(true);
    const before = await owner.getType(type);

    await declare(key.client, [type, "core.note", "system.view"]);
    expect(await creatable(type)).toBe(false);
    expect(await creatable(type, stranger)).toBe(false);
    expect((await owner.getType(type)).data.revision).toBe(
      before.data.revision,
    );
    // A shipped type stays creatable, and a system type never is.
    expect(await creatable("core.note")).toBe(true);
    expect(await creatable("system.view")).toBe(false);
    expect(await creatable("system.folder")).toBe(false);

    await declare(key.client, []);
    expect(await creatable(type)).toBe(true);
    await declare(key.client, [type]);
    expect(await creatable(type)).toBe(false);
    const revoked = await local(server).revokeKey(key.id);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    expect(await creatable(type)).toBe(true);
  });

  it("answers true while a registration that writes the type carries it back, and false again once that key no longer writes it", async () => {
    const type = await registered();
    const oneWay = await connector([type]);
    const twoWay = await connector([type, "core.note"]);
    await declare(twoWay.client, []);
    // A two-way connector's type: its only writer does not list it.
    expect(await creatable(type)).toBe(true);
    await declare(oneWay.client, [type]);
    expect(await creatable(type)).toBe(true);

    const narrowed = await local(server).updateKey(twoWay.id, {
      type_permissions: { "core.note": "write" },
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
    expect(await creatable(type)).toBe(false);
  });

  it("answers true when the only registration that lists a type has a key that may not write it", async () => {
    const type = await registered();
    const writer = await connector([type]);
    const elsewhere = await connector(["core.note"]);
    await declare(elsewhere.client, [type]);
    expect(await creatable(type)).toBe(true);
    // The witness: the same declaration from a key that writes the type.
    await declare(writer.client, [type]);
    expect(await creatable(type)).toBe(false);
  });

  it("answers false for a one-way type beside a key that writes it by * alone, unless that key lists it, and true beside one that names it", async () => {
    const type = await registered();
    const oneWay = await connector([type]);
    const every = await connector(["*"]);
    await declare(oneWay.client, [type]);
    await declare(every.client, []);
    expect(await creatable(type)).toBe(false);

    // The witness: the same second registration, writing the type by name.
    for (const named of [type, "user.*"]) {
      const narrowed = await local(server).updateKey(every.id, {
        type_permissions: { "*": "write", [named]: "write" },
      });
      expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
      expect(await creatable(type), named).toBe(true);
    }

    const widened = await local(server).updateKey(every.id, {
      type_permissions: { "*": "write" },
    });
    expect(widened.status, JSON.stringify(widened.error)).toBe(200);
    const revoked = await local(server).revokeKey(oneWay.id);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    // Nobody names the type now, and `*` alone lists nothing.
    expect(await creatable(type)).toBe(true);
    await declare(every.client, [type]);
    expect(await creatable(type)).toBe(false);
    const gone = await local(server).revokeKey(every.id);
    expect(gone.status, JSON.stringify(gone.error)).toBe(200);
  });

  it("answers false for every app.* type, with no connector near it", async () => {
    const part = fresh();
    const id = `app.creatable${part}.state`;
    const made = await owner.registerType({
      id,
      creatable: true,
      fields: { title: { type: "string" } },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect(made.data.creatable).toBe(false);
    expect(await creatable(id)).toBe(false);
    // The witness: the same definition outside `app.`.
    expect(await creatable(await registered())).toBe(true);
  });

  it("takes an item of a type that is not creatable from a key that may write it", async () => {
    const oneWay = await registered();
    const hidden = `app.creatable${fresh()}.state`;
    const made = await owner.registerType({
      id: hidden,
      fields: { title: { type: "string" } },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const key = await connector([oneWay]);
    await declare(key.client, [oneWay]);
    for (const type of [oneWay, hidden]) {
      expect(await creatable(type), type).toBe(false);
      const written = await owner.createItem({
        type,
        properties: { title: "made by a person" },
      });
      expect(written.status, JSON.stringify(written.error)).toBe(201);
    }
  });

  it("normalizes a type written back with its creatable as one without, and still refuses a key no type has", async () => {
    const id = await registered();
    const normalize = (more: Record<string, unknown>) =>
      owner.rawRequest("/types/normalize", {
        method: "POST",
        body: { id, fields: { title: { type: "string" } }, ...more },
      });
    const without = await normalize({});
    expect(without.status, JSON.stringify(without.error)).toBe(200);
    await expectMatchesSchema("POST", "/types/normalize", 200, without.data);
    for (const creatable of [true, false]) {
      const answered = await normalize({ creatable });
      expect(answered.status, JSON.stringify(answered.error)).toBe(200);
      expect(answered.data).toEqual(without.data);
    }
    const refused = await normalize({ createable: true });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_schema");
  });

  it("answers true once the only registration's key has expired", async () => {
    const type = await registered();
    const expiring = await connector([type], {
      expires_at: new Date(
        Date.now() + server.clockOffsetMs + HOUR_MS,
      ).toISOString(),
    });
    await declare(expiring.client, [type]);
    expect(await creatable(type)).toBe(false);
    await server.advanceClock(2 * HOUR_MS);
    expect(await creatable(type)).toBe(true);
  });

  it("answers true for a type a connector reaches only through its plugin's mapping", async () => {
    const plugin = await installed(owner);
    const key = await connectorKey(server, plugin);
    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, 0),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    await declare(key.client, [plugin.ticket, plugin.issue]);
    // The witness: the mapping lets the key write the ticket type, and the
    // same registration holds the kind's own type.
    const written = await key.client.createItem({
      type: plugin.ticket,
      properties: { title: "mapped", reporter: "tracker" },
    });
    expect(written.status, JSON.stringify(written.error)).toBe(201);
    expect(await creatable(plugin.issue)).toBe(false);
    expect(await creatable(plugin.ticket)).toBe(true);
  });

  it("answers creatable on a registration and a replacement, and takes a type written back with it, storing none of it", async () => {
    const id = `user.creatable${fresh()}`;
    const key = await connector([id]);
    await declare(key.client, [id]);
    const made = await owner.registerType({
      id,
      creatable: true,
      fields: { title: { type: "string" } },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema("POST", "/types", 201, made.data);
    expect(made.data.creatable).toBe(false);

    const read = await owner.getType(id);
    const replaced = await owner.replaceType(id, {
      ...read.data,
      creatable: true,
    });
    expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
    await expectMatchesSchema("PUT", "/types/{id}", 200, replaced.data);
    expect(replaced.data.creatable).toBe(false);
    expect(replaced.data.revision).toBe(read.data.revision);
  });

  it("is named by marfa_overview on a type that is not creatable, and left out otherwise", async () => {
    const type = await registered();
    const key = await connector([type]);
    const agent = await mint(server, `creatable-agent-${fresh()}`, [], {
      "*": "read",
    });
    const mcp = await connectMcp(server.apiUrl, agent.key);
    try {
      const asked = async () =>
        toolResult(await callTool(mcp, "marfa_overview", { type })).type;
      expect(await asked()).not.toHaveProperty("creatable");
      await declare(key.client, [type]);
      expect(await asked()).toHaveProperty("creatable", false);
    } finally {
      await mcp.close();
    }
  });
});
