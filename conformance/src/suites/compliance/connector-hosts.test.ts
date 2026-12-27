import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  approvedAppToken,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  connectorBundle,
  connectorKey,
  fresh,
  linkedHost,
  ownerKey,
} from "../../utils/plugin-connector.js";

// Boots a server of its own: hosts and links are the instance's.

const FIFTEEN_MINUTES_MS = 15 * 60 * 1000;

let server: FreshServer;
let owner: MarfaClient;
let ownerKeyId: string;
// Making a host or a fresh link needs a recent sign-in, which a key never has.
let local: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-hosts");
  // Schema checks read the served document. A file that boots its own server has no shared one.
  if (!process.env.MARFA_API_URL) {
    process.env.MARFA_API_URL = server.apiUrl;
  }
  const made = await ownerKey(server, [
    "schema.write",
    "connectors.manage",
    "keys.manage",
    "keys.mint",
    "audit.read",
    "grants.manage",
  ]);
  owner = made.client;
  ownerKeyId = made.id;
  local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function plugin(label: string): Promise<{ name: string; type: string }> {
  const part = fresh();
  const name = `${label}-${part}`;
  const root = `${label.replaceAll("-", "")}${part}`;
  const installed = await owner.installPlugin(
    connectorBundle(name, root, `${label}-${part}`),
  );
  expect(installed.status, JSON.stringify(installed.error)).toBe(201);
  return { name, type: `${root}.entry` };
}

function client(key?: string): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: key });
}

describe("making a host", () => {
  it("makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes", async () => {
    const before = Date.now() + server.clockOffsetMs;
    const made = await local.createConnectorHost("  Studio Mac  ");
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema("POST", "/connector-hosts", 201, made.data);
    expect(made.data.host).toMatchObject({
      name: "Studio Mac",
      linked: false,
      last_seen_at: null,
      connectors: [],
    });
    expect(made.data.code).toMatch(/^[A-Za-z0-9_-]{20,}$/);
    const origin = new URL(made.data.link).origin;
    expect(made.data.link).toBe(`${origin}/connect#${made.data.code}`);
    const expires = Date.parse(made.data.expires_at);
    const created = Date.parse(made.data.host.created_at);
    expect(expires - created).toBe(FIFTEEN_MINUTES_MS);
    expect(created).toBeGreaterThanOrEqual(before - 5_000);
    expect(made.data.host.link_expires_at).toBe(made.data.expires_at);
    const read = await owner.getConnectorHost(made.data.host.id);
    expect(read.status).toBe(200);
    expect(JSON.stringify(read.data)).not.toContain(made.data.code);
    const listed = await owner.listConnectorHosts();
    expect(JSON.stringify(listed.data)).not.toContain(made.data.code);

    for (const name of [undefined, "", "   ", 7, "n".repeat(101)]) {
      const refused = await owner.createConnectorHost(name);
      expect(refused.status, String(name)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(JSON.stringify(refused.error?.error.details)).toContain("name");
    }
  });

  it("refuses 403 every host door to a key without connectors.manage", async () => {
    const { name } = await plugin("unmanaged");
    const made = await local.createConnectorHost(`unmanaged ${fresh()}`);
    const id = made.data.host.id;
    const lacking = (await ownerKey(server, ["schema.write", "keys.mint"]))
      .client;
    const doors = [
      () => lacking.createConnectorHost("not made"),
      () => lacking.listConnectorHosts(),
      () => lacking.getConnectorHost(id),
      () => lacking.linkConnectorHost(id),
      () => lacking.removeConnectorHost(id),
      () => lacking.assignConnector(name, id),
    ];
    for (const door of doors) {
      const refused = await door();
      expect(refused.status).toBe(403);
      expect(refused.error?.error.details?.required_scope).toBe(
        "connectors.manage",
      );
    }
    const still = await owner.getConnectorHost(id);
    expect(still.data.link_expires_at).toBe(made.data.expires_at);
    expect((await owner.getPlugin(name)).data.connector_host).toBeNull();
    const hosts = await owner.listConnectorHosts();
    expect(hosts.data.data.map((host) => host.name)).not.toContain("not made");
  });

  it("lists and reads hosts with their connectors, and answers 404 connector_host_not_found for one that does not exist", async () => {
    const { name } = await plugin("listed");
    const first = await local.createConnectorHost(`listed one ${fresh()}`);
    const second = await local.createConnectorHost(`listed two ${fresh()}`);
    expect(
      (await owner.assignConnector(name, second.data.host.id)).status,
    ).toBe(200);
    const listed = await owner.listConnectorHosts();
    expect(listed.status).toBe(200);
    await expectMatchesSchema("GET", "/connector-hosts", 200, listed.data);
    expect(listed.data.next_cursor).toBeNull();
    const ids = listed.data.data.map((host) => host.id);
    expect(ids.indexOf(first.data.host.id)).toBeLessThan(
      ids.indexOf(second.data.host.id),
    );
    const read = await owner.getConnectorHost(second.data.host.id);
    expect(read.status).toBe(200);
    await expectMatchesSchema("GET", "/connector-hosts/{id}", 200, read.data);
    expect(read.data).toMatchObject({
      id: second.data.host.id,
      linked: false,
      connectors: [{ plugin: name, version: "1.0.0", key_minted: false }],
    });
    expect(
      listed.data.data.find((host) => host.id === second.data.host.id),
    ).toEqual(read.data);
    const unknown = "01890000-0000-7000-8000-000000000000";
    for (const answer of [
      await owner.getConnectorHost(unknown),
      await owner.linkConnectorHost(unknown),
      await owner.removeConnectorHost(unknown),
    ]) {
      expect(answer.status).toBe(404);
      expect(answer.error?.error.code).toBe("connector_host_not_found");
    }
  });
});

describe("redeeming a link", () => {
  it("redeems a link once, minting a key that holds connectors.host alone, and answers 404 connector_link_not_found to a second use and nothing else minted", async () => {
    const made = await local.createConnectorHost(`redeemed ${fresh()}`);
    const id = made.data.host.id;
    const redeemed = await owner.redeemConnectorLink({ code: made.data.code });
    expect(redeemed.status, JSON.stringify(redeemed.error)).toBe(201);
    await expectMatchesSchema(
      "POST",
      "/connector-hosts/redeem",
      201,
      redeemed.data,
    );
    expect(redeemed.data.host).toEqual({ id, name: made.data.host.name });
    const keys = await owner.listKeys();
    const key = keys.data.data.find((held) => held.id === redeemed.data.key_id);
    expect(key).toMatchObject({
      permissions: ["connectors.host"],
      source: `connector-host:${id}`,
      sources: [],
      type_permissions: {},
      edge_permissions: {},
      extension_permissions: {},
      metadata_permissions: {},
      profile_permissions: {},
    });
    const linked = await owner.getConnectorHost(id);
    expect(linked.data).toMatchObject({ linked: true, link_expires_at: null });
    const count = keys.data.data.length;

    const again = await owner.redeemConnectorLink({ code: made.data.code });
    expect(again.status).toBe(404);
    expect(again.error?.error.code).toBe("connector_link_not_found");
    expect((await owner.listKeys()).data.data).toHaveLength(count);
    expect((await client(redeemed.data.key).connectorHostSelf()).status).toBe(
      200,
    );
  });

  it("revokes the host's old key when a fresh link is redeemed", async () => {
    const host = await linkedHost(server, `moved ${fresh()}`);
    const fresh_link = await local.linkConnectorHost(host.id);
    expect(fresh_link.status, JSON.stringify(fresh_link.error)).toBe(200);
    await expectMatchesSchema(
      "POST",
      "/connector-hosts/{id}/link",
      200,
      fresh_link.data,
    );
    expect(fresh_link.data.host.id).toBe(host.id);
    expect((await host.client.connectorHostSelf()).status).toBe(200);
    const redeemed = await owner.redeemConnectorLink({
      code: fresh_link.data.code,
    });
    expect(redeemed.status).toBe(201);
    expect(redeemed.data.key_id).not.toBe(host.keyId);
    expect((await host.client.connectorHostSelf()).status).toBe(401);
    expect((await client(redeemed.data.key).connectorHostSelf()).status).toBe(
      200,
    );
  });

  it("answers 404 connector_link_not_found to an expired code, a code whose host was removed, a replaced code and a made-up one, and mints nothing", async () => {
    const count = (await owner.listKeys()).data.data.length;
    const replaced = await local.createConnectorHost(`replaced ${fresh()}`);
    const replacing = await local.linkConnectorHost(replaced.data.host.id);
    expect(replacing.status).toBe(200);
    const removed = await local.createConnectorHost(`removed ${fresh()}`);
    expect((await owner.removeConnectorHost(removed.data.host.id)).status).toBe(
      200,
    );
    const made_up = "a".repeat(43);
    for (const code of [
      replaced.data.code,
      removed.data.code,
      made_up,
      "not a code",
      "",
    ]) {
      const refused = await owner.redeemConnectorLink({ code });
      expect(refused.status, code).toBe(404);
      expect(refused.error?.error.code).toBe("connector_link_not_found");
    }
    for (const body of [{}, { code: 7 }, { code: null }]) {
      const refused = await owner.redeemConnectorLink(body);
      expect(refused.status, JSON.stringify(body)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
    }
    const ending = await local.createConnectorHost(`ending ${fresh()}`);
    await server.advanceClock(FIFTEEN_MINUTES_MS + 1_000);
    const expired = await owner.redeemConnectorLink({
      code: ending.data.code,
    });
    expect(expired.status).toBe(404);
    expect(expired.error?.error.code).toBe("connector_link_not_found");
    expect((await owner.listKeys()).data.data).toHaveLength(count);
    for (const id of [replaced.data.host.id, ending.data.host.id]) {
      expect((await owner.getConnectorHost(id)).data.linked).toBe(false);
    }
    // The witness: the replacing link, made before the clock moved, has ended too,
    // and a link made now redeems.
    const now = await local.linkConnectorHost(ending.data.host.id);
    expect(
      (await owner.redeemConnectorLink({ code: now.data.code })).status,
    ).toBe(201);
  });
});

describe("a host's key", () => {
  it("refuses the host's key 401 on every door but its own, and its own doors 403 to every other credential", async () => {
    const { name, type } = await plugin("gated");
    const host = await linkedHost(server, `gated ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const doors: [
      string,
      () => Promise<{ status: number; error?: { error: { code: string } } }>,
    ][] = [
      ["plugins", () => host.client.listPlugins()],
      ["plugin", () => host.client.getPlugin(name)],
      [
        "install",
        () => host.client.installPlugin(connectorBundle("x", "x", "x")),
      ],
      ["keys", () => host.client.listKeys()],
      ["current key", () => host.client.getCurrentKey()],
      [
        "mint",
        () =>
          host.client.createKey({ label: "x", source: "x", permissions: [] }),
      ],
      ["types", () => host.client.listTypes()],
      ["type", () => host.client.getType(type)],
      [
        "register",
        () =>
          host.client.registerType({
            id: "user.hosted",
            guidance: "Owner words.",
            fields: { title: { type: "string" } },
          } as never),
      ],
      ["items", () => host.client.listItems()],
      ["item", () => host.client.createItem({ type, properties: {} })],
      ["connectors", () => host.client.listConnectors()],
      [
        "register connector",
        () => host.client.registerConnector({ name: "x" }),
      ],
      ["hosts", () => host.client.listConnectorHosts()],
      ["host", () => host.client.getConnectorHost(host.id)],
      ["assign", () => host.client.assignConnector(name, null)],
      ["read cloud link", () => host.client.rawRequest("/cloud/link")],
      [
        "start cloud link",
        () =>
          host.client.rawRequest("/cloud/link", {
            method: "POST",
            body: { sign_in_address: "keep" },
          }),
      ],
      [
        "end cloud link",
        () => host.client.rawRequest("/cloud/link", { method: "DELETE" }),
      ],
    ];
    for (const [label, door] of doors) {
      const refused = await door();
      expect(refused.status, label).toBe(401);
      expect(refused.error?.error.code, label).toBe("unauthorized");
    }
    // The witness: its own doors answer it.
    expect((await host.client.connectorHostSelf()).status).toBe(200);
    expect((await host.client.mintConnectorKey(name)).status).toBe(201);

    const connector = await connectorKey(server, host, name);
    const others = [owner, connector.client];
    for (const other of others) {
      expect((await other.connectorHostSelf()).status).toBe(403);
      expect((await other.mintConnectorKey(name)).status).toBe(403);
    }
    expect((await client().connectorHostSelf()).status).toBe(401);
    expect((await client().mintConnectorKey(name)).status).toBe(401);
  });

  it("refuses connectors.host to a key mint or update, from local authority too", async () => {
    const local = new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    });
    for (const minter of [local, owner]) {
      const refused = await minter.createKey({
        label: "a host's power",
        source: `host-power-${fresh()}`,
        permissions: ["connectors.host"],
      });
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
    }
    const plain = await local.createKey({
      label: "widened later",
      source: `host-power-${fresh()}`,
      permissions: ["audit.read"],
    });
    expect(plain.status, JSON.stringify(plain.error)).toBe(201);
    const widened = await local.updateKey(plain.data.id, {
      permissions: ["audit.read", "connectors.host"],
    });
    expect(widened.status).toBe(400);
    expect(widened.error?.error.code).toBe("validation_error");
    // The witness: the same update without it is taken, and a key minted with nothing named lacks it.
    const kept = await local.updateKey(plain.data.id, {
      permissions: ["audit.read", "connectors.manage"],
    });
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    const everything = await local.createKey({
      label: "everything a key can be given",
      source: `host-power-${fresh()}`,
    });
    expect(everything.status, JSON.stringify(everything.error)).toBe(201);
    expect(everything.data.permissions).toHaveLength(14);
    expect(everything.data.permissions).not.toContain("connectors.host");
  });

  it("answers a host only the connectors assigned to it, and records when it was last seen", async () => {
    const mine = await plugin("mine");
    const theirs = await plugin("theirs");
    const host = await linkedHost(server, `seen ${fresh()}`);
    const other = await linkedHost(server, `other ${fresh()}`);
    expect(
      (await owner.getConnectorHost(host.id)).data.last_seen_at,
    ).toBeNull();
    const assigned = await owner.assignConnector(mine.name, host.id);
    expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
    await expectMatchesSchema(
      "PUT",
      "/plugins/{name}/connector",
      200,
      assigned.data,
    );
    expect(assigned.data).toEqual({
      plugin: mine.name,
      source: assigned.data.source,
      host: host.id,
      key_minted: false,
    });
    expect((await owner.getPlugin(mine.name)).data.connector_host).toBe(
      host.id,
    );
    expect((await owner.assignConnector(theirs.name, other.id)).status).toBe(
      200,
    );
    const self = await host.client.connectorHostSelf();
    expect(self.status).toBe(200);
    await expectMatchesSchema("GET", "/connector-hosts/self", 200, self.data);
    const installed = await owner.getPlugin(mine.name);
    expect(self.data).toEqual({
      id: host.id,
      name: expect.any(String),
      connectors: [
        {
          plugin: mine.name,
          version: "1.0.0",
          fingerprint: installed.data.fingerprint,
          connector: installed.data.connector,
          registration_id: null,
          key_minted: false,
          key_id: null,
          sandbox_start_sequence: 0,
          paused: false,
          run_requested_at: null,
          run_every_minutes: 15,
        },
      ],
    });
    const seen = await owner.getConnectorHost(host.id);
    expect(seen.data.last_seen_at).not.toBeNull();
    const connector = await connectorKey(server, host, mine.name);
    const registered = await connector.client.registerConnector({
      name: "Mine",
    });
    expect(registered.status).toBe(201);
    const after = await host.client.connectorHostSelf();
    expect(after.data.connectors[0]).toMatchObject({
      registration_id: registered.data.id,
      key_minted: true,
      key_id: connector.id,
      sandbox_start_sequence: 0,
    });
    const unassigned = await owner.assignConnector(mine.name, null);
    expect(unassigned.data.host).toBeNull();
    expect((await owner.getPlugin(mine.name)).data.connector_host).toBeNull();
    expect((await host.client.connectorHostSelf()).data.connectors).toEqual([]);
  });
});

describe("a connector's key", () => {
  it("mints a connector key with the manifest's source and write on its kinds' types, which registers itself and writes its types", async () => {
    const { name, type } = await plugin("minted");
    const host = await linkedHost(server, `minting ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const made = await host.client.mintConnectorKey(name);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema(
      "POST",
      "/connector-hosts/self/connectors/{plugin}/key",
      201,
      made.data,
    );
    const source = (await owner.getPlugin(name)).data.connector as {
      source: string;
    };
    expect(made.data).toMatchObject({ plugin: name, source: source.source });
    const key = (await owner.listKeys()).data.data.find(
      (held) => held.id === made.data.key_id,
    );
    expect(key).toMatchObject({
      source: source.source,
      permissions: [],
      sources: [],
      type_permissions: { [type]: "write" },
      edge_permissions: {},
      extension_permissions: {},
      metadata_permissions: {},
      profile_permissions: {},
      default_tier: "feed",
    });
    const connector = client(made.data.key);
    const registered = await connector.registerConnector({ name: "Minted" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    expect(registered.data).toMatchObject({
      source: source.source,
      key_id: made.data.key_id,
    });
    const written = await connector.createItem({
      type,
      properties: { note: "from the connector" },
    });
    expect(written.status, JSON.stringify(written.error)).toBe(201);
    expect(written.data.item.source).toBe(source.source);
    const elsewhere = await connector.createItem({
      type: "core.note",
      properties: { content: "outside its kinds" },
    });
    expect(elsewhere.status).toBe(403);
  });

  const typeMap = async (id: string) =>
    (await owner.listKeys()).data.data.find((held) => held.id === id)
      ?.type_permissions;
  const register = async (
    key: string,
    status: 200 | 201 = 201,
  ): Promise<string> => {
    const made = await client(key).registerConnector({ name: "Entries" });
    expect(made.status, JSON.stringify(made.error)).toBe(status);
    await expectMatchesSchema("POST", "/connectors", status, made.data);
    expect(await problems(made.data.id)).toEqual(made.data.problems);
    return made.data.id;
  };
  const problems = async (id: string): Promise<Record<string, string>> => {
    const read = await owner.getConnector(id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    const { data } = (await owner.listConnectors()).data;
    expect(data.find((held) => held.id === id)?.problems).toEqual(
      read.data.problems,
    );
    return read.data.problems as Record<string, string>;
  };
  const attention = async (id: string): Promise<string | undefined> => {
    const { data } = (await local.rawRequest("/attention")).data as {
      data: { reference: string; description: string }[];
    };
    return data.find(({ reference }) => reference === id)?.description;
  };
  const note = (type: string) => ({ type, properties: { note: "an entry" } });
  const refused = (answer: {
    status: number;
    error?: { error: { code: string } };
  }) => {
    expect(answer.status).toBe(403);
    expect(answer.error?.error.code).toBe("type_not_permitted");
  };

  it("takes a type its plugin brought out of a connector's key when the type is deleted, so neither that key nor the next reaches the owner's type of the same ID", async () => {
    const { name, type } = await plugin("voice-memos");
    const host = await linkedHost(server, `brought ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);

    // The witness: while the type is the plugin's, the key writes it.
    const first = await connectorKey(server, host, name);
    expect(await typeMap(first.id)).toEqual({ [type]: "write" });
    const id = await register(first.key);
    expect(await problems(id)).toEqual({});
    const brought = await first.client.createItem(note(type));
    expect(brought.status, JSON.stringify(brought.error)).toBe(201);

    expect((await owner.deleteType(type, true)).status).toBe(200);
    expect(await typeMap(first.id)).toEqual({});
    const gone = `To let this connector write the type ${type}, remove the plugin ${name}, then install it and set up its connector again. This instance does not hold the type.`;
    expect(await problems(id)).toEqual({ [`type_not_written:${type}`]: gone });

    const own = await owner.registerType({
      id: type,
      fields: { note: { type: "string" } },
    });
    expect(own.status, JSON.stringify(own.error)).toBe(201);
    const item = await owner.createItem(note(type));
    expect(item.status, JSON.stringify(item.error)).toBe(201);

    const action = `To let this connector write the type ${type}, remove the plugin ${name}, delete the type, then install the plugin and set up its connector again.`;
    const mintAgain = async () => {
      const key = await connectorKey(server, host, name);
      return { ...key, connector: await register(key.key, 200) };
    };
    for (const held of [() => ({ ...first, connector: id }), mintAgain]) {
      const { connector, ...key } = await held();
      expect(await typeMap(key.id)).toEqual({});
      expect(await problems(connector)).toEqual({
        [`type_not_written:${type}`]: `${action} The plugin did not bring the type here.`,
      });
      expect(await attention(connector)).toContain(action);
      refused(await key.client.getItem(item.data.item.id));
      refused(await key.client.createItem(note(type)));
      refused(await key.client.deleteItem(item.data.item.id));
    }
  });

  it("lists a type its plugin brought that a connector's key does not hold, until the owner revokes the key and the host mints another", async () => {
    const { name, type } = await plugin("restored");
    const host = await linkedHost(server, `restored ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const archive = await owner.exportArchive();
    expect(archive.status).toBe(200);
    expect((await owner.deleteType(type)).status).toBe(200);
    const before = await connectorKey(server, host, name);
    const id = await register(before.key);

    const restored = await local.restoreArchive(archive.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    refused(await before.client.createItem(note(type)));
    const action = `To let this connector write the type ${type}, revoke its key, and its host makes a new one.`;
    expect(await problems(id)).toEqual({
      [`type_not_written:${type}`]: `${action} The plugin ${name} brought the type, but the key does not hold it.`,
    });
    expect(await attention(id)).toContain(action);

    expect((await owner.revokeKey(before.id)).status).toBe(200);
    expect(await problems(id)).toEqual({});
    const self = (await host.client.connectorHostSelf()).data;
    expect(self.connectors).toMatchObject([
      { plugin: name, key_minted: false },
    ]);
    const after = await connectorKey(server, host, name);
    expect(await problems(await register(after.key, 200))).toEqual({});
    expect((await after.client.createItem(note(type))).status).toBe(201);
  });

  it("lists no type of a connector's kinds that no enabled kind lands on", async () => {
    const { name, type } = await plugin("elsewhere");
    const host = await linkedHost(server, `elsewhere ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const target = `user.elsewhere-${fresh()}`;
    const made = await owner.registerType({
      id: target,
      fields: { note: { type: "string" } },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const key = await connectorKey(server, host, name);
    const id = await register(key.key);
    expect((await owner.deleteType(type)).status).toBe(200);
    const own = await owner.registerType({
      id: type,
      fields: { note: { type: "string" } },
    });
    expect(own.status, JSON.stringify(own.error)).toBe(201);
    expect(Object.keys(await problems(id))).toEqual([
      `type_not_written:${type}`,
    ]);

    const saved = await owner.saveConnectorMapping(name, {
      version: 0,
      kinds: {
        entry: {
          enabled: true,
          target_type: target,
          tier: "feed",
          status_overrides: {},
          fields: { note: { from: "note" } },
        },
      },
    });
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    expect(await problems(id)).toEqual({});
    expect((await key.client.createItem(note(target))).status).toBe(201);
  });

  it("revokes the connector key a host minted when it mints again, and when the connector moves to another host or is unassigned", async () => {
    const { name } = await plugin("remint");
    const host = await linkedHost(server, `remint ${fresh()}`);
    const next = await linkedHost(server, `remint next ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const first = await connectorKey(server, host, name);
    const second = await connectorKey(server, host, name);
    expect((await first.client.registerConnector({ name: "x" })).status).toBe(
      401,
    );
    const registered = await second.client.registerConnector({ name: "x" });
    expect(registered.status).toBe(201);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    expect(
      (await second.client.sendConnectorHeartbeat(registered.data.id)).status,
    ).toBe(200);
    const moved = await owner.assignConnector(name, next.id);
    expect(moved.data).toMatchObject({ host: next.id, key_minted: false });
    expect(
      (await second.client.sendConnectorHeartbeat(registered.data.id)).status,
    ).toBe(401);
    const third = await connectorKey(server, next, name);
    expect((await owner.assignConnector(name, null)).status).toBe(200);
    expect((await third.client.registerConnector({ name: "x" })).status).toBe(
      401,
    );
  });

  it("refuses 403 a vendor move to a key a host minted, given grants.manage, which the owner's key gets past", async () => {
    const { name } = await plugin("vendormove");
    const host = await linkedHost(server, `vendor ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const made = await host.client.mintConnectorKey(name);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const widened = await owner.updateKey(made.data.key_id, {
      permissions: ["grants.manage"],
    });
    expect(widened.status, JSON.stringify(widened.error)).toBe(200);
    const witness = await ownerKey(server, ["grants.manage"]);
    const move = (key: string) =>
      fetch(`${server.apiUrl}/app-vendors/app.v${fresh()}`, {
        method: "PUT",
        headers: {
          authorization: `Bearer ${key}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({ client_id: "no-such-client" }),
      });
    const refused = await move(made.data.key);
    expect(refused.status).toBe(403);
    const body = (await refused.json()) as { error: { code: string } };
    expect(body.error.code).toBe("forbidden");
    expect((await move(witness.key)).status).not.toBe(403);
  });

  it("answers 404 plugin_not_found to a host minting for a plugin not assigned to it", async () => {
    const { name } = await plugin("unassigned");
    const host = await linkedHost(server, `unassigned ${fresh()}`);
    const other = await linkedHost(server, `assigned ${fresh()}`);
    const count = (await owner.listKeys()).data.data.length;
    for (const plugin_name of [name, "no-such-plugin"]) {
      const refused = await host.client.mintConnectorKey(plugin_name);
      expect(refused.status, plugin_name).toBe(404);
      expect(refused.error?.error.code).toBe("plugin_not_found");
    }
    expect((await owner.assignConnector(name, other.id)).status).toBe(200);
    const elsewhere = await host.client.mintConnectorKey(name);
    expect(elsewhere.status).toBe(404);
    expect((await owner.listKeys()).data.data).toHaveLength(count);
    // The witness: the host it is assigned to mints it.
    expect((await other.client.mintConnectorKey(name)).status).toBe(201);
  });

  it("keeps a connector's host and key through a newer version of its plugin", async () => {
    const part = fresh();
    const name = `updated-${part}`;
    const root = `updated${part}`;
    expect(
      (await owner.installPlugin(connectorBundle(name, root, name))).status,
    ).toBe(201);
    const host = await linkedHost(server, `updated ${part}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const connector = await connectorKey(server, host, name);
    const updated = await owner.installPlugin(
      connectorBundle(name, root, name, { version: "1.1.0" }),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    expect(updated.data.connector_host).toBe(host.id);
    expect((await connector.client.getCurrentKey()).status).toBe(200);
    const self = await host.client.connectorHostSelf();
    expect(self.data.connectors[0]).toMatchObject({
      plugin: name,
      version: "1.1.0",
      key_minted: true,
    });
  });
});

describe("assigning and removing", () => {
  it("refuses 404 assigning a plugin with no connector or a host that does not exist", async () => {
    const part = fresh();
    const { connector: _connector, ...bare } = connectorBundle(
      `bare-${part}`,
      `bare${part}`,
      "unused",
    );
    expect((await owner.installPlugin(bare)).status).toBe(201);
    const host = await local.createConnectorHost(`assigning ${part}`);
    const none = await owner.assignConnector(`bare-${part}`, host.data.host.id);
    expect(none.status).toBe(404);
    expect(none.error?.error.code).toBe("connector_not_found");
    expect(none.error?.error.details?.plugin).toBe(`bare-${part}`);
    const missing = await owner.assignConnector("no-such-plugin", null);
    expect(missing.status).toBe(404);
    expect(missing.error?.error.code).toBe("plugin_not_found");
    const { name } = await plugin("assigning");
    const nowhere = await owner.assignConnector(
      name,
      "01890000-0000-7000-8000-000000000000",
    );
    expect(nowhere.status).toBe(404);
    expect(nowhere.error?.error.code).toBe("connector_host_not_found");
    for (const body of [{}, { host: 7 }]) {
      const refused = await owner.rawRequest(`/plugins/${name}/connector`, {
        method: "PUT",
        body,
      });
      expect(refused.status, JSON.stringify(body)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
    }
    expect((await owner.getPlugin(name)).data.connector_host).toBeNull();
  });

  it("removes a host: revokes its key and every connector key it minted, and unassigns its connectors", async () => {
    const one = await plugin("hosted-one");
    const two = await plugin("hosted-two");
    const host = await linkedHost(server, `removed ${fresh()}`);
    for (const { name } of [one, two]) {
      expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    }
    const first = await connectorKey(server, host, one.name);
    const second = await connectorKey(server, host, two.name);
    const removed = await owner.removeConnectorHost(host.id);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    await expectMatchesSchema(
      "DELETE",
      "/connector-hosts/{id}",
      200,
      removed.data,
    );
    expect(removed.data.removed.id).toBe(host.id);
    expect(removed.data.revoked_keys).toBe(3);
    expect([...removed.data.unassigned].sort()).toEqual(
      [one.name, two.name].sort(),
    );
    expect((await host.client.connectorHostSelf()).status).toBe(401);
    expect((await first.client.getCurrentKey()).status).toBe(401);
    expect((await second.client.getCurrentKey()).status).toBe(401);
    expect((await owner.getConnectorHost(host.id)).status).toBe(404);
    for (const { name } of [one, two]) {
      expect((await owner.getPlugin(name)).data.connector_host).toBeNull();
    }
    // The witness: the owner's own key still stands.
    expect((await owner.getCurrentKey()).status).toBe(200);
  });
});

describe("the record of hosts", () => {
  it("audits making, linking, redeeming and removing a host, assigning a connector and minting its key", async () => {
    const { name } = await plugin("audited");
    const made = await local.createConnectorHost(`audited ${fresh()}`);
    const id = made.data.host.id;
    const linked = await local.linkConnectorHost(id);
    const redeemed = await owner.redeemConnectorLink({
      code: linked.data.code,
    });
    expect((await owner.assignConnector(name, id)).status).toBe(200);
    const host = client(redeemed.data.key);
    const minted = await host.mintConnectorKey(name);
    expect(minted.status).toBe(201);
    expect((await owner.removeConnectorHost(id)).status).toBe(200);
    for (const action of [
      "connector_host.create",
      "connector_host.link",
      "connector_host.redeem",
      "connector_host.remove",
    ]) {
      const entries = await owner.listAudit({ action, resource_id: id });
      expect(entries.status).toBe(200);
      expect(entries.data.data, action).toHaveLength(1);
    }
    const assigned = await owner.listAudit({
      action: "plugin.connector_assign",
      resource_id: name,
    });
    expect(assigned.data.data.map((entry) => entry.details.host)).toEqual([id]);
    const mints = await owner.listAudit({
      action: "connector.key_mint",
      resource_id: name,
    });
    expect(mints.data.data).toHaveLength(1);
    expect(mints.data.data[0]?.details).toMatchObject({
      host: id,
      key_id: minted.data.key_id,
    });
  });

  it("keeps every link code, host key and connector key out of audit entries, the log and refusals", async () => {
    const { name } = await plugin("secrets");
    const made = await local.createConnectorHost(`secrets ${fresh()}`);
    const code = made.data.code as string;
    const redeemed = await owner.redeemConnectorLink({ code });
    const hostKey = redeemed.data.key as string;
    expect((await owner.assignConnector(name, made.data.host.id)).status).toBe(
      200,
    );
    const minted = await client(hostKey).mintConnectorKey(name);
    const connectorKeyText = minted.data.key as string;
    // The witness: each was answered once, so each was there to leak.
    for (const secret of [code, hostKey, connectorKeyText]) {
      expect(secret.length).toBeGreaterThan(20);
    }
    const again = await owner.redeemConnectorLink({ code });
    const refusals = [
      again,
      await client(hostKey).listKeys(),
      await client(connectorKeyText).connectorHostSelf(),
      await owner.mintConnectorKey(name),
    ];
    const audit = await owner.listAudit({ limit: 200 });
    expect(audit.status).toBe(200);
    expect(audit.data.data.length).toBeGreaterThan(0);
    const log = await server.output();
    expect(log.length).toBeGreaterThan(0);
    for (const secret of [code, hostKey, connectorKeyText]) {
      for (const refusal of refusals) {
        expect(JSON.stringify(refusal.error)).not.toContain(secret);
      }
      expect(JSON.stringify(audit.data)).not.toContain(secret);
      expect(log).not.toContain(secret);
    }
    expect(ownerKeyId).toBeTruthy();
  });
});

describe("ending a host's key", () => {
  async function revokeCount(id: string): Promise<number> {
    const entries = await owner.listAudit({
      action: "key.revoke",
      resource_id: id,
      limit: 20,
    });
    expect(entries.status, JSON.stringify(entries.error)).toBe(200);
    return entries.data.data.length;
  }

  it("revokes the connector keys a host minted when its key is revoked, and a second revoke answers as an unknown key", async () => {
    const { name } = await plugin("ended");
    const host = await linkedHost(server, `ended ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const replaced = await connectorKey(server, host, name);
    const current = await connectorKey(server, host, name);
    // The witness: a later mint already ended the key it replaced.
    expect((await replaced.client.getCurrentKey()).status).toBe(401);
    expect(await revokeCount(replaced.id)).toBe(1);
    expect((await current.client.getCurrentKey()).status).toBe(200);

    const part = fresh();
    const parent = await owner.createKey({
      label: `ordinary ${part}`,
      source: `ordinary-${part}`,
      permissions: ["keys.mint"],
      type_permissions: { "core.note": "read" },
    });
    expect(parent.status, JSON.stringify(parent.error)).toBe(201);
    const child = await client(parent.data.key).createKey({
      label: `child ${part}`,
      source: `ordinary-child-${part}`,
      permissions: [],
      type_permissions: { "core.note": "read" },
    });
    expect(child.status, JSON.stringify(child.error)).toBe(201);
    const childClient = client(child.data.key);
    expect((await childClient.getCurrentKey()).status).toBe(200);

    const revoked = await owner.revokeKey(host.keyId);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    expect(revoked.data).toEqual({ ok: true });
    expect((await host.client.connectorHostSelf()).status).toBe(401);
    expect((await current.client.getCurrentKey()).status).toBe(401);
    await expectMatchesSchema("DELETE", "/keys/{id}", 200, revoked.data);
    expect(await revokeCount(current.id)).toBe(1);
    expect(await revokeCount(replaced.id)).toBe(1);
    expect(await revokeCount(host.keyId)).toBe(1);
    // The witness: a key this host did not mint still answers.
    expect((await childClient.getCurrentKey()).status).toBe(200);
    const read = await owner.getConnectorHost(host.id);
    expect(read.status).toBe(200);
    expect(read.data).toMatchObject({
      linked: false,
      connectors: [{ plugin: name, key_minted: false }],
    });
    expect((await owner.getPlugin(name)).data.connector_host).toBe(host.id);

    const again = await owner.revokeKey(host.keyId);
    expect(again.status).toBe(404);
    expect(again.error?.error.code).toBe("key_not_found");
    expect(again.error?.error.message).toContain("already revoked");
    expect(await revokeCount(host.keyId)).toBe(1);
    expect(await revokeCount(current.id)).toBe(1);
  });

  it("revokes no further key for a host with no connector key, or whose connector key is already revoked or expired", async () => {
    const bare = await linkedHost(server, `bare ${fresh()}`);
    const bareRevoke = await owner.revokeKey(bare.keyId);
    expect(bareRevoke.status, JSON.stringify(bareRevoke.error)).toBe(200);
    expect(bareRevoke.data).toEqual({ ok: true });
    expect((await bare.client.connectorHostSelf()).status).toBe(401);
    expect((await owner.getConnectorHost(bare.id)).data).toMatchObject({
      linked: false,
      connectors: [],
    });
    expect(await revokeCount(bare.keyId)).toBe(1);

    const { name } = await plugin("spent");
    const spent = await linkedHost(server, `spent ${fresh()}`);
    expect((await owner.assignConnector(name, spent.id)).status).toBe(200);
    const revokedKey = await connectorKey(server, spent, name);
    expect((await revokedKey.client.getCurrentKey()).status).toBe(200);
    expect((await owner.revokeKey(revokedKey.id)).status).toBe(200);
    expect(await revokeCount(revokedKey.id)).toBe(1);
    const spentRevoke = await owner.revokeKey(spent.keyId);
    expect(spentRevoke.status).toBe(200);
    expect(spentRevoke.data).toEqual({ ok: true });
    expect(await revokeCount(revokedKey.id)).toBe(1);
    expect((await owner.getConnectorHost(spent.id)).data.connectors).toEqual([
      expect.objectContaining({ plugin: name, key_minted: false }),
    ]);

    const { name: expiredName } = await plugin("expired");
    const aging = await linkedHost(server, `aging ${fresh()}`);
    expect((await owner.assignConnector(expiredName, aging.id)).status).toBe(
      200,
    );
    const expiring = await connectorKey(server, aging, expiredName);
    expect((await expiring.client.getCurrentKey()).status).toBe(200);
    const seen = await owner.getConnectorHost(aging.id);
    const expiresAt = new Date(
      Date.parse(seen.data.updated_at) + 60_000,
    ).toISOString();
    const timed = await owner.updateKey(expiring.id, { expires_at: expiresAt });
    expect(timed.status, JSON.stringify(timed.error)).toBe(200);
    await server.advanceClock(120_000);
    expect((await expiring.client.getCurrentKey()).status).toBe(401);
    expect(await revokeCount(expiring.id)).toBe(0);
    const aged = await owner.revokeKey(aging.keyId);
    expect(aged.status, JSON.stringify(aged.error)).toBe(200);
    expect(aged.data).toEqual({ ok: true });
    expect(await revokeCount(expiring.id)).toBe(0);
    expect((await owner.getConnectorHost(aging.id)).data.connectors).toEqual([
      expect.objectContaining({ plugin: expiredName, key_minted: false }),
    ]);
  });

  it("revokes the connector keys minted under a host's old key when a fresh link is redeemed", async () => {
    const { name } = await plugin("relinked");
    const host = await linkedHost(server, `relinked ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const replaced = await connectorKey(server, host, name);
    const current = await connectorKey(server, host, name);
    expect((await replaced.client.getCurrentKey()).status).toBe(401);
    expect(await revokeCount(replaced.id)).toBe(1);
    expect((await current.client.getCurrentKey()).status).toBe(200);
    const link = await local.linkConnectorHost(host.id);
    expect(link.status, JSON.stringify(link.error)).toBe(200);
    const redeemed = await owner.redeemConnectorLink({ code: link.data.code });
    expect(redeemed.status, JSON.stringify(redeemed.error)).toBe(201);
    expect((await host.client.connectorHostSelf()).status).toBe(401);
    expect((await current.client.getCurrentKey()).status).toBe(401);
    expect((await client(redeemed.data.key).connectorHostSelf()).status).toBe(
      200,
    );
    expect(await revokeCount(current.id)).toBe(1);
    expect(await revokeCount(replaced.id)).toBe(1);
    expect((await owner.getConnectorHost(host.id)).data).toMatchObject({
      linked: true,
      connectors: [{ plugin: name, key_minted: false }],
    });
    expect((await owner.getPlugin(name)).data.connector_host).toBe(host.id);
  });

  it("leaves a key an ordinary key or an app minted when a host's key is revoked", async () => {
    const { name } = await plugin("untouched");
    const host = await linkedHost(server, `untouched ${fresh()}`);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const minted = await connectorKey(server, host, name);
    const part = fresh();
    const parent = await owner.createKey({
      label: `parent ${part}`,
      source: `parent-${part}`,
      permissions: ["keys.mint"],
      type_permissions: { "core.note": "read" },
    });
    expect(parent.status, JSON.stringify(parent.error)).toBe(201);
    const child = await client(parent.data.key).createKey({
      label: `kept ${part}`,
      source: `kept-${part}`,
      permissions: [],
      type_permissions: { "core.note": "read" },
    });
    expect(child.status, JSON.stringify(child.error)).toBe(201);
    const childClient = client(child.data.key);
    const token = await approvedAppToken(server, ["keys.mint", "content:read"]);
    const appMade = await client(token).createKey({
      label: `app ${part}`,
      source: `app-made-${part}`,
    });
    expect(appMade.status, JSON.stringify(appMade.error)).toBe(201);
    const appClient = client(appMade.data.key);

    expect((await owner.revokeKey(parent.data.id)).status).toBe(200);
    expect((await childClient.getCurrentKey()).status).toBe(200);
    expect((await minted.client.getCurrentKey()).status).toBe(200);
    expect((await appClient.getCurrentKey()).status).toBe(200);

    const revoked = await owner.revokeKey(host.keyId);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    expect((await minted.client.getCurrentKey()).status).toBe(401);
    expect((await childClient.getCurrentKey()).status).toBe(200);
    expect((await appClient.getCurrentKey()).status).toBe(200);
  });
});

describe("the redeem door's limit", () => {
  let limited: FreshServer;

  beforeAll(async () => {
    limited = await bootFreshServer("connector-hosts-limited", {
      MARFA_RATE_LIMIT_ENABLED: "true",
    });
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await limited?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it(
    "refuses 429 rate_limited redemptions from one address past ten in fifteen minutes",
    { retry: 0 },
    async () => {
      // The retry would start past the limit this test spends.
      const anyone = new MarfaClient({ baseUrl: limited.apiUrl });
      for (let tried = 0; tried < 10; tried += 1) {
        const refused = await anyone.redeemConnectorLink({ code: "made-up" });
        expect(refused.status, String(tried)).toBe(404);
      }
      const spent = await anyone.redeemConnectorLink({ code: "made-up" });
      expect(spent.status).toBe(429);
      expect(spent.error?.error.code).toBe("rate_limited");
    },
  );
});
