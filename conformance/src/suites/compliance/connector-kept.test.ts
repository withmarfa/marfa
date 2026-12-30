import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import type { MarfaClient } from "../../client/api.js";
import type { KeptConnectorSourceRow } from "../../client/types.js";
import {
  archiveLines,
  editLineFile,
  itemsArchive,
  ndjson,
} from "../../utils/archive.js";
import { mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  clientsFor,
  DISK_ONLY,
  everythingClient,
} from "../../utils/own-blob-server.js";
import {
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";
import { signedInApp } from "../../utils/signed-in.js";

// A server of its own, since the list names every source the instance keeps something for.
let server: FreshServer;
let owner: MarfaClient;
let manager: MarfaClient;

const PROCESS = "kept";

beforeAll(async () => {
  server = await bootFreshServer("connector-kept", DISK_ONLY);
  owner = await everythingClient(server);
  manager = (await mint(server, "manager", ["connectors.manage"], {})).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

async function connector(
  label: string,
  source?: string,
  on = server,
): Promise<RegisteredConnector> {
  const held = await connectorOn(on, label, {
    keyChanges: { type_permissions: { "core.note": "write" } },
    ...(source !== undefined && { source }),
  });
  await take(held.client, held.id);
  return held;
}

async function take(client: MarfaClient, id: string): Promise<void> {
  const taken = await client.takeConnectorHold(id, PROCESS);
  expect(taken.status, JSON.stringify(taken.error)).toBe(200);
}

async function note(by: MarfaClient): Promise<string> {
  const made = await by.createItem({
    type: "core.note",
    properties: { title: "brought in" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function purge(id: string): Promise<void> {
  expect((await owner.deleteItem(id)).status).toBe(200);
  const purged = await owner.purgeItem(id);
  expect(purged.status, JSON.stringify(purged.error)).toBe(200);
}

async function writeState({ client, id }: RegisteredConnector): Promise<void> {
  const put = await client.replaceConnectorState(id, {
    process: PROCESS,
    state: { cursor: "42" },
    problems: { feed: "Feed unavailable" },
  });
  expect(put.status, JSON.stringify(put.error)).toBe(200);
}

async function agree(
  { client, id }: Pick<RegisteredConnector, "client" | "id">,
  items: string[],
): Promise<void> {
  const written = await client.writeConnectorAgreements(id, {
    process: PROCESS,
    set: items.map((item_id) => ({
      item_id,
      waiting: false,
      record: { etag: "1" },
      link: `record of ${item_id}`,
    })),
  });
  expect(written.data?.written, JSON.stringify(written.error)).toBe(
    items.length,
  );
}

async function remove(held: RegisteredConnector) {
  const removed = await owner.removePlugin(held.plugin);
  expect(removed.status, JSON.stringify(removed.error)).toBe(200);
  return removed.data as {
    kept: { connector: Omit<KeptConnectorSourceRow, "plugin"> };
  };
}

async function listed(by = manager): Promise<KeptConnectorSourceRow[]> {
  const read = await by.listKeptConnectorSources();
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  await expectMatchesSchema("GET", "/connectors/kept", 200, read.data);
  expect(read.data.next_cursor).toBeNull();
  return read.data.data;
}

const rowOf = async (source: string, by = manager) =>
  (await listed(by)).find((row) => row.source === source);

async function clear(source: string, by = manager) {
  const answer = await by.clearKeptConnectorSource(source);
  if (answer.status === 200) {
    await expectMatchesSchema(
      "DELETE",
      "/connectors/kept/{source}",
      200,
      answer.data,
    );
  }
  return answer;
}

const refusal = (answer: { status: number; error?: unknown }) => {
  const { code, details } = (
    answer.error as { error: { code: string; details?: unknown } }
  ).error;
  return { status: answer.status, code, details };
};

const NOT_FOUND = { status: 404, code: "source_not_found", details: undefined };

/** The records an archive carries for a source, by the kind of their line. */
async function carried(source: string, by = owner): Promise<string[]> {
  const archive = await by.exportArchive();
  expect(archive.status).toBe(200);
  return archiveLines<Record<string, { source?: string }>>(
    archive.data,
    "instance",
  )
    .flatMap((line) => Object.entries(line))
    .filter(
      ([kind, body]) => kind.startsWith("connector_") && body.source === source,
    )
    .map(([kind]) => kind)
    .sort();
}

describe("a source a removed plugin's connector left", () => {
  it("is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay", async () => {
    const gone = await connector("gone");
    const other = await connector("other");
    await writeState(gone);
    await writeState(other);
    const mine = await note(gone.client);
    const [agreed, purged] = [await note(owner), await note(owner)];
    await agree(gone, [mine, agreed, purged]);
    await agree(other, [agreed]);
    await purge(purged);
    const named = await owner.rawRequest(`/sources/${gone.source}`, {
      method: "PATCH",
      body: { name: "Tracker", mark: "lucide:bug" },
    });
    expect(named.status, JSON.stringify(named.error)).toBe(200);
    expect(await rowOf(gone.source)).toBeUndefined();

    const kept = { state: true, agreements: 2, purged_links: 1 };
    const { kept: left } = await remove(gone);
    expect(left.connector).toEqual({ source: gone.source, ...kept });
    await remove(other);
    const row = { source: gone.source, plugin: null, ...kept };
    const beside = {
      source: other.source,
      plugin: null,
      state: true,
      agreements: 1,
      purged_links: 0,
    };
    expect(await listed()).toEqual(
      [row, beside].sort((a, b) => (a.source < b.source ? -1 : 1)),
    );
    expect(await carried(gone.source)).toEqual([
      "connector_agreement",
      "connector_agreement",
      "connector_purged_link",
      "connector_state",
    ]);

    const cleared = await clear(gone.source);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(cleared.data).toEqual(row);

    expect(await listed()).toEqual([beside]);
    expect(await carried(gone.source)).toEqual([]);
    expect(await carried(other.source)).toEqual([
      "connector_agreement",
      "connector_state",
    ]);
    const item = await owner.getItem(mine);
    expect(item.status).toBe(200);
    expect(item.data.item.source).toBe(gone.source);
    expect((await owner.rawRequest(`/sources/${gone.source}`)).data).toEqual(
      named.data,
    );

    const { data: audited } = await owner.listAudit({
      resource_id: gone.source,
      action: "connector_state.delete",
    });
    expect(
      audited.data.map(({ resource_type, details }) => ({
        resource_type,
        details,
      })),
    ).toEqual([
      { resource_type: "source", details: { source: gone.source, ...kept } },
    ]);
    expect((await clear(other.source)).status).toBe(200);
  });

  it("is listed and cleared where it keeps purged links alone, and a second clear answers 404", async () => {
    const held = await connector("links-alone");
    const [first, second] = [await note(owner), await note(owner)];
    await agree(held, [first, second]);
    await purge(first);
    await purge(second);
    await remove(held);
    const row = {
      source: held.source,
      plugin: null,
      state: false,
      agreements: 0,
      purged_links: 2,
    };
    expect(await rowOf(held.source)).toEqual(row);
    expect((await clear(held.source)).data).toEqual(row);
    expect(refusal(await clear(held.source))).toEqual(NOT_FOUND);
    expect(await rowOf(held.source)).toBeUndefined();
  });

  it("starts from nothing when its plugin is installed again after the clear", async () => {
    const held = await connector("again");
    await writeState(held);
    const [agreed, purged] = [await note(owner), await note(owner)];
    await agree(held, [agreed, purged]);
    await purge(purged);
    await remove(held);
    expect((await clear(held.source)).status).toBe(200);

    const next = await connector("again", held.source);
    const state = await next.client.getConnectorState(next.id);
    expect(state.data).toEqual({
      state: {},
      problems: {},
      updated_at: null,
      restored_at: null,
      restored_event_id: null,
    });
    const found = await next.client.lookupConnectorAgreements(next.id, [
      agreed,
      purged,
    ]);
    expect(found.data).toEqual({ data: [], purged: [] });
  });
});

describe("a source a restore brought", () => {
  // Codes a path must carry whole: reserved characters, and the names of the paths beside this one.
  const SOURCES = ["a/b?c#d%2F é", "agreements", "kept", "state"];

  it("is listed and cleared with no plugin of it here, whatever characters its code holds", async () => {
    const fresh = await bootFreshServer("connector-kept-restored", DISK_ONLY);
    const { local } = clientsFor(fresh);
    const item_id = uuidv7();
    const archive = editLineFile(
      itemsArchive(
        [
          {
            id: item_id,
            type: "core.note",
            source: "elsewhere",
            properties: { title: "agreed" },
          },
        ],
        [],
        [],
        (manifest) => ({ ...manifest, connector_purged_link_count: 0 }),
      ),
      "instance",
      () =>
        ndjson(
          SOURCES.flatMap((source) => [
            { connector_state: { source, state: { cursor: "7" } } },
            {
              connector_agreement: {
                source,
                item_id,
                waiting: true,
                record: {},
                link: null,
              },
            },
            {
              connector_purged_link: {
                source,
                item_id: uuidv7(),
                link: "record-1",
                purged_at: "2026-10-03T09:30:00.000Z",
              },
            },
          ]),
        ),
    );
    const restored = await local.restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const row = (source: string) => ({
      source,
      plugin: null,
      state: true,
      agreements: 1,
      purged_links: 1,
    });
    expect(await listed(local)).toEqual(SOURCES.map(row));
    for (const [at, source] of SOURCES.entries()) {
      expect((await clear(source, local)).data).toEqual(row(source));
      expect(await listed(local)).toEqual(SOURCES.slice(at + 1).map(row));
    }
  });

  it("is cleared while its plugin is installed and its connector has not registered, and says which plugin", async () => {
    const held = await connector("unregistered");
    await writeState(held);
    await remove(held);
    const next = await connectorOn(server, "unregistered", {
      source: held.source,
      register: false,
    });
    const row = {
      source: held.source,
      plugin: next.plugin,
      state: true,
      agreements: 0,
      purged_links: 0,
    };
    expect(await rowOf(held.source)).toEqual(row);
    expect((await clear(held.source)).data).toEqual(row);
    expect((await owner.getPlugin(next.plugin)).status).toBe(200);
  });
});

describe("a source a registration names", () => {
  it("is refused once a connector registers between the list and the clear, naming the registration, which clears it", async () => {
    const held = await connector("arrives");
    await writeState(held);
    await remove(held);
    expect(await rowOf(held.source)).toMatchObject({ state: true });

    const next = await connector("arrives", held.source);
    const refused = await clear(held.source);
    expect(refusal(refused)).toEqual({
      status: 409,
      code: "connector_source_held",
      details: { source: held.source, connector_id: next.id },
    });
    expect(await rowOf(held.source)).toBeUndefined();
    const state = await next.client.getConnectorState(next.id);
    expect(state.data.state).toEqual({ cursor: "42" });
    expect((await manager.deleteConnectorState(next.id)).status).toBe(200);
    expect((await next.client.getConnectorState(next.id)).data.state).toEqual(
      {},
    );
  });

  it("is decided on the state the write commits, for a clear held while a connector registers", async ({
    signal,
  }) => {
    const held = await connector("held");
    await writeState(held);
    await remove(held);
    const next = await connectorOn(server, "held", {
      source: held.source,
      register: false,
    });
    await server.setFault("hold:connector-write");
    const pending = clear(held.source);
    try {
      await server.waitForHold("hold:connector-write", signal);
      await next.register();
    } finally {
      await server.clearFault("hold:connector-write");
    }
    expect(refusal(await pending)).toMatchObject({
      status: 409,
      code: "connector_source_held",
    });
    const state = await next.client.getConnectorState(next.id);
    expect(state.data.state).toEqual({ cursor: "42" });
  });
});

describe("who lists and clears what a source keeps", () => {
  it("takes connectors.manage of a key, an app and the private socket, and refuses every other credential alike whether or not the source keeps anything", async () => {
    const held = await connector("who");
    await writeState(held);
    await remove(held);
    const its = await connectorOn(server, "who", {
      source: held.source,
      register: false,
    });
    const without = {
      key: (await mint(server, `plain-${randomUUID()}`, [], {})).client,
      app: await signedInApp(server, "content:read"),
      "the plugin's own key": its.client,
    };
    for (const [who, client] of Object.entries(without)) {
      const forbidden = {
        status: 403,
        code: "forbidden",
        details: { required_scope: "connectors.manage" },
      };
      expect(refusal(await client.listKeptConnectorSources()), who).toEqual(
        forbidden,
      );
      const [kept, absent] = [
        await clear(held.source, client),
        await clear(`absent-${randomUUID()}`, client),
      ];
      expect(refusal(kept), who).toEqual(forbidden);
      expect(absent.error, who).toEqual(kept.error);
    }

    const { local } = clientsFor(server);
    const app = await signedInApp(server, "content:read connectors.manage");
    for (const client of [local, app]) {
      expect(await rowOf(held.source, client)).toMatchObject({ state: true });
    }
    expect((await clear(held.source, app)).status).toBe(200);
    expect(refusal(await clear(held.source, local))).toEqual(NOT_FOUND);
  });

  it("refuses 400 a code no source can have", async () => {
    for (const code of [" padded", "x".repeat(201)]) {
      expect(refusal(await clear(code))).toMatchObject({
        status: 400,
        code: "validation_error",
      });
    }
    // The witness: the longest code is looked for.
    expect(refusal(await clear("x".repeat(200)))).toEqual(NOT_FOUND);
  });
});
