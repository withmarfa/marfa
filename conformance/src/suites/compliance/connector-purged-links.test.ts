import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import type { MarfaClient } from "../../client/api.js";
import type { MarfaItem } from "../../client/types.js";
import {
  archiveLines,
  archiveManifest,
  editLineFile,
  itemsArchive,
  ndjson,
} from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { callTool, connectMcp, toolResult } from "../../utils/mcp.js";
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
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import {
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own, since a test empties the whole bin and another restores an archive.
let server: FreshServer;
let owner: MarfaClient;

const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;
const LINK_CAP = 16_384;

beforeAll(async () => {
  server = await bootFreshServer("connector-purged-links", DISK_ONLY);
  owner = await everythingClient(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

interface Connector {
  held: RegisteredConnector;
  client: MarfaClient;
  id: string;
  process: string;
}

async function take(
  held: RegisteredConnector,
  client: MarfaClient,
  id: string,
): Promise<Connector> {
  const process = randomUUID();
  const taken = await client.takeConnectorHold(id, process);
  expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  return { held, client, id, process };
}

async function connector(
  label: string,
  source?: string,
  on = server,
  types: Record<string, "read" | "write"> = { "core.note": "write" },
): Promise<Connector> {
  const held = await connectorOn(on, label, {
    keyChanges: { type_permissions: types },
    ...(source !== undefined && { source }),
  });
  return take(held, held.client, held.id);
}

async function note(
  by = owner,
  given: { id?: string; tags?: string[] } = {},
): Promise<string> {
  const made = await by.createItem({
    type: "core.note",
    properties: { title: "agreed" },
    ...given,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function agree(
  mine: Connector,
  links: Record<string, string | null | undefined>,
): Promise<void> {
  const written = await mine.client.writeConnectorAgreements(mine.id, {
    process: mine.process,
    set: Object.entries(links).map(([item_id, link]) => ({
      item_id,
      waiting: false,
      record: { etag: "secret of the record" },
      ...(link !== undefined && { link }),
    })),
  });
  expect(written.status, JSON.stringify(written.error)).toBe(200);
  expect(written.data.written).toBe(Object.keys(links).length);
}

/** An app's vendor that no earlier try of a test used. */
const vendor = () => `app.v${randomUUID().replaceAll("-", "")}`;

async function purge(id: string, by = owner): Promise<void> {
  const binned = await by.deleteItem(id);
  expect(binned.status, JSON.stringify(binned.error)).toBe(200);
  const purged = await by.purgeItem(id);
  expect(purged.status, JSON.stringify(purged.error)).toBe(200);
}

/** The connector its plugin's next key registers, once its host has it again. */
async function successor(mine: Connector): Promise<Connector> {
  const assigned = await owner.assignConnector(
    mine.held.plugin,
    mine.held.hostId,
  );
  expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
  const { client } = await mine.held.remint();
  const registered = await client.registerConnector({ name: "again" });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return { ...mine, client, id: registered.data.id };
}

async function looked(mine: Connector, ids: string[]) {
  const read = await mine.client.lookupConnectorAgreements(mine.id, ids);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  await expectMatchesSchema(
    "POST",
    "/connectors/{id}/agreements/lookup",
    200,
    read.data,
  );
  return read.data;
}

async function links(
  mine: Connector,
  ids: string[],
): Promise<Record<string, string>> {
  const { purged } = await looked(mine, ids);
  return Object.fromEntries(purged.map((row) => [row.item_id, row.link]));
}

async function listed(mine: Connector) {
  const read = await mine.client.listPurgedLinks(mine.id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  await expectMatchesSchema(
    "GET",
    "/connectors/{id}/agreements/purged",
    200,
    read.data,
  );
  return read.data.data;
}

describe("what a purge leaves of an agreement", () => {
  it("answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link", async () => {
    const mine = await connector("kept");
    const [linked, plain, replaced] = [
      await note(),
      await note(),
      await note(),
    ];
    await agree(mine, { [linked]: "record-1", [plain]: undefined });
    await agree(mine, { [replaced]: "record-3" });
    await agree(mine, { [replaced]: undefined });
    const before = await looked(mine, [linked, plain, replaced]);
    expect(before.data.map((row) => row.link)).toEqual([
      "record-1",
      null,
      null,
    ]);
    expect(before.purged).toEqual([]);

    const from = Date.now();
    for (const id of [linked, plain, replaced]) await purge(id);
    const after = await looked(mine, [replaced, plain, linked, linked]);
    expect(after).toEqual({
      data: [],
      purged: [
        {
          item_id: linked,
          link: "record-1",
          purged_at: expect.stringMatching(ISO),
        },
      ],
    });
    const at = Date.parse(after.purged[0]!.purged_at);
    expect(at).toBeGreaterThanOrEqual(from - 1000);
    expect(at).toBeLessThanOrEqual(Date.now() + 1000);
    expect(await listed(mine)).toEqual([
      { ...after.purged[0], restored_at: null },
    ]);
    const agreements = await mine.client.listConnectorAgreements(mine.id);
    expect(agreements.data.data).toEqual([]);
  });

  it("keeps the link by every way an owner purges: one item, a part with its host, a bulk action, the purge tool and the whole bin", async ({
    signal,
  }) => {
    const mine = await connector("every-way");
    const tag = `bulk-${randomUUID()}`;
    const [one, host, part, tool, bin] = [
      await note(),
      await note(),
      await note(),
      await note(),
      await note(),
    ];
    const bulk = await note(owner, { tags: [tag] });
    const ids = [one, host, part, bulk, tool, bin];
    const attached = await owner.createEdge({
      from_id: part,
      to_id: host,
      edge_type: "attached-to",
    });
    expect(attached.status, JSON.stringify(attached.error)).toBe(201);
    const expected = Object.fromEntries(ids.map((id) => [id, `link of ${id}`]));
    await agree(mine, expected);
    for (const id of [one, host, bulk, tool, bin]) {
      expect((await owner.deleteItem(id)).status).toBe(200);
    }
    // The witness: an item in the bin still has its agreement, and no purged link.
    const binned = await looked(mine, ids);
    expect(binned.data).toHaveLength(6);
    expect(binned.purged).toEqual([]);

    expect((await owner.purgeItem(one)).status).toBe(200);
    expect((await owner.purgeItem(host)).status).toBe(200);
    const acted = await owner.bulkAction({
      action: "purge",
      confirm: "PURGE",
      filter: { tags: [tag], state: "trashed" },
    });
    expect(acted.status, JSON.stringify(acted.error)).toBe(202);
    await pollUntil(
      "the bulk purge to take its item",
      async () =>
        (await owner.getItem(bulk, "any")).status === 404 || undefined,
      signal,
    );
    const admin = await connectMcp(
      server.apiUrl,
      server.workingKey,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const shown = toolResult(
        await callTool(admin, "marfa_purge", { ids: [tool] }),
      );
      expect(shown.goes_with).toMatchObject({ connector_agreements: 1 });
      const done = toolResult(
        await callTool(admin, "marfa_purge", {
          ids: [tool],
          confirm: shown.confirm,
        }),
      );
      expect(done.purged).toBe(1);
    } finally {
      await admin.close();
    }
    expect(await links(mine, ids)).toEqual(
      Object.fromEntries(
        [one, host, part, bulk, tool].map((id) => [id, expected[id]]),
      ),
    );
    const emptied = await owner.rawRequest("/trash/empty", { method: "POST" });
    expect(emptied.status, JSON.stringify(emptied.error)).toBe(200);
    expect(await links(mine, ids)).toEqual(expected);
  });

  it("keeps the link of an item purged while it stands, with an app's data, with the data of an app that is ended and by a view's delete, and announces each the connector still reads as active", async ({
    signal,
  }) => {
    const { local } = clientsFor(server);
    const [owners, given] = [vendor(), vendor()];
    const mine = await connector("standing", undefined, server, {
      "*": "read",
      [`${owners}.*`]: "read",
      [`${given}.*`]: "read",
    });
    const setting = async (under: string) => {
      const type = `${under}.setting`;
      const registered = await owner.registerType({
        id: type,
        version: 1,
        fields: { title: { type: "string" } },
      } as never);
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
      const made = await owner.createItem({
        type,
        properties: { title: "kept" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item.id;
    };
    const [data, ended] = [await setting(owners), await setting(given)];
    const viewed = await owner.createView({
      title: "Notes",
      query: { types: ["core.note"] },
    });
    expect(viewed.status, JSON.stringify(viewed.error)).toBe(201);
    const view = viewed.data.item.id;
    const binned = await note();
    const expected = Object.fromEntries(
      [data, ended, view, binned].map((id) => [id, `link of ${id}`]),
    );
    await agree(mine, expected);

    // A connector's key reaches no vendor an app holds, so it agrees the item before the app does.
    const origin = await issuerOrigin(server);
    const scope = "content:write";
    const app = await registerApp(server, scope);
    await connect(server, origin, await signIn(server, origin), app, scope);
    const moved = await local.rawRequest(`/app-vendors/${given}`, {
      method: "PUT",
      body: { client_id: app.clientId },
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    const grants = await local.rawRequest<{
      data: { id: string; client_id: string }[];
    }>("/grants");
    const grant = grants.data.data.find(
      ({ client_id }) => client_id === app.clientId,
    )!;

    const { events } = await withStreamAtCursor(
      server.apiUrl,
      mine.held.key,
      { signal },
      async (stream) => {
        for (const path of [
          `/app-vendors/${owners}/data`,
          `/grants/${grant.id}?remove_data=true`,
        ]) {
          const gone = await local.rawRequest(path, { method: "DELETE" });
          expect(gone.status, JSON.stringify([path, gone.error])).toBe(200);
        }
        expect((await owner.deleteView(view)).status).toBe(200);
        // The witness: an item purged from the bin is announced as trashed.
        await purge(binned);
        return collectUntil(
          stream,
          (seen) =>
            seen.some(
              ({ event, data }) =>
                event === "item.purged" &&
                (data as { item: MarfaItem }).item.id === binned,
            ),
          "the purge from the bin",
          signal,
        );
      },
    );
    expect(
      Object.fromEntries(
        events
          .filter(({ event }) => event === "item.purged")
          .map(({ data }) => (data as { item: MarfaItem }).item)
          .map(({ id, state }) => [id, state]),
      ),
    ).toEqual({ [data]: "active", [view]: "active", [binned]: "trashed" });
    expect((await owner.getItem(ended)).status).toBe(404);
    expect(await links(mine, Object.keys(expected))).toEqual(expected);
  });

  it("keeps the link while the connector is paused, assigned to no host or has no registration", async () => {
    const mine = await connector("idle");
    const ids = [await note(), await note(), await note()];
    const [paused, unassigned, unregistered] = ids as [string, string, string];
    const expected = Object.fromEntries(ids.map((id) => [id, `link of ${id}`]));
    await agree(mine, expected);
    const pausing = await owner.controlConnector(mine.held.plugin, "pause");
    expect(pausing.status, JSON.stringify(pausing.error)).toBe(200);
    await purge(paused);
    const removed = await owner.assignConnector(mine.held.plugin, null);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    await purge(unassigned);
    const dropped = await owner.deleteConnector(mine.id);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    await purge(unregistered);
    expect(await links(await successor(mine), ids)).toEqual(expected);
  });

  it("keeps no link for the connector whose own key purges the item, and keeps another connector's", async () => {
    const mine = await connector("purges");
    const other = await connector("reads-too");
    const [withdrawn, deleted] = [
      await note(mine.client),
      await note(mine.client),
    ];
    for (const one of [mine, other])
      await agree(one, { [withdrawn]: "record-1", [deleted]: "record-2" });
    await purge(withdrawn, mine.client);
    // The witness: an owner's purge of the same connector's item keeps it.
    await purge(deleted);
    const ids = [withdrawn, deleted];
    expect(await links(mine, ids)).toEqual({ [deleted]: "record-2" });
    expect(await links(other, ids)).toEqual({
      [withdrawn]: "record-1",
      [deleted]: "record-2",
    });
  });

  it("drops the purged link once an item of that ID is created again, whose own purge keeps only what is agreed since", async () => {
    const mine = await connector("back");
    const [back, stays] = [await note(), await note()];
    await agree(mine, { [back]: "record-1", [stays]: "record-2" });
    await purge(back);
    await purge(stays);
    expect(await links(mine, [back, stays])).toEqual({
      [back]: "record-1",
      [stays]: "record-2",
    });

    await note(owner, { id: back });
    expect(await looked(mine, [back])).toEqual({ data: [], purged: [] });
    expect((await listed(mine)).map((row) => row.item_id)).toEqual([stays]);
    await purge(back);
    expect(await links(mine, [back, stays])).toEqual({ [stays]: "record-2" });
  });
});

describe("reading and clearing purged links", () => {
  it("clears a purged link by its item's ID, counts it, and skips the ID once it is gone", async () => {
    const mine = await connector("clears");
    const [purged, live] = [await note(), await note()];
    await agree(mine, { [purged]: "record-1", [live]: "record-2" });
    await purge(purged);
    const clear = () =>
      mine.client.writeConnectorAgreements(mine.id, {
        process: mine.process,
        clear: [purged, live],
      });
    const first = await clear();
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(first.data).toEqual({ written: 0, cleared: 2, skipped: [] });
    expect(await looked(mine, [purged, live])).toEqual({
      data: [],
      purged: [],
    });
    expect((await clear()).data).toEqual({
      written: 0,
      cleared: 0,
      skipped: [purged],
    });
  });

  it("answers a purged link to its own connector's key alone, and lets no other connector clear it", async () => {
    const mine = await connector("own");
    const other = await connector("stranger");
    const id = await note();
    await agree(mine, { [id]: "record-1" });
    await purge(id);
    for (const by of [other.client, owner, clientsFor(server).local]) {
      const refused = await by.listPurgedLinks(mine.id);
      expect(refused.status, JSON.stringify(refused.data)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(await looked(other, [id])).toEqual({ data: [], purged: [] });
    expect(await listed(other)).toEqual([]);
    const cleared = await other.client.writeConnectorAgreements(other.id, {
      process: other.process,
      clear: [id],
    });
    expect(cleared.data).toEqual({ written: 0, cleared: 0, skipped: [id] });
    expect(await links(mine, [id])).toEqual({ [id]: "record-1" });
  });

  it("lists purged links a page at a time, the one purged longest ago first", async () => {
    const mine = await connector("pages");
    const ids = [await note(), await note(), await note()];
    await agree(mine, Object.fromEntries(ids.map((id) => [id, `of ${id}`])));
    const order = [ids[2]!, ids[0]!, ids[1]!];
    for (const id of order) {
      await purge(id);
      // Two purges in one millisecond come in the order of their IDs.
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    const read: string[] = [];
    let cursor: string | undefined;
    do {
      const page = await mine.client.listPurgedLinks(mine.id, {
        limit: 2,
        ...(cursor !== undefined && { cursor }),
      });
      expect(page.status, JSON.stringify(page.error)).toBe(200);
      expect(page.data.data.length).toBeLessThanOrEqual(2);
      read.push(...page.data.data.map((row) => row.item_id));
      cursor = page.data.next_cursor ?? undefined;
    } while (cursor !== undefined);
    expect(read).toEqual(order);

    const undeclared = await mine.client.rawRequest(
      `/connectors/${mine.id}/agreements/purged?waiting=true`,
    );
    expect(undeclared.status).toBe(400);
    expect(undeclared.error?.error.code).toBe("validation_error");
    expect(undeclared.error?.error.details?.unknown_parameters).toEqual([
      "waiting",
    ]);

    const made = await owner.bulkItems(
      Array.from({ length: 48 }, () => ({
        type: "core.note",
        properties: { title: "one of many" },
      })),
    );
    const many = made.data.results.map((row) => row.id as string);
    await agree(mine, Object.fromEntries(many.map((id) => [id, `of ${id}`])));
    for (const id of many) await purge(id);
    const first = await mine.client.listPurgedLinks(mine.id);
    expect(first.data.data).toHaveLength(50);
    expect(first.data.next_cursor).not.toBeNull();
    const whole = await mine.client.listPurgedLinks(mine.id, { limit: 51 });
    expect(whole.data.data).toHaveLength(51);
    expect(whole.data.next_cursor).toBeNull();
  });

  it("takes a link of 1 to 16384 characters, or none, and refuses any other and one that holds a NUL, writing nothing", async () => {
    const mine = await connector("bounds");
    const ids = [await note(), await note(), await note()];
    const [longest, shortest, none] = ids as [string, string, string];
    const long = "\u{1F4CE}".repeat(LINK_CAP);
    await agree(mine, { [longest]: long, [shortest]: "x", [none]: null });
    const held = async () =>
      Object.fromEntries(
        (await looked(mine, ids)).data.map((row) => [row.item_id, row.link]),
      );
    const kept = { [longest]: long, [shortest]: "x", [none]: null };
    expect(await held()).toEqual(kept);
    for (const link of [
      "",
      "x".repeat(LINK_CAP + 1),
      7,
      {},
      "\u0000abc",
      "a\u0000bc",
      "abc\u0000",
    ]) {
      const refused = await mine.client.writeConnectorAgreements(mine.id, {
        process: mine.process,
        set: [
          { item_id: none, waiting: false, record: {}, link: "written" },
          {
            item_id: shortest,
            waiting: false,
            record: {},
            link: link as never,
          },
        ],
      });
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("set.1.link");
    }
    expect(await held()).toEqual(kept);
  });

  it("keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state", async () => {
    const mine = await connector("removed");
    const [before, during] = [await note(), await note()];
    await agree(mine, { [before]: "record-1", [during]: "record-2" });
    await purge(before);

    const removed = await owner.removePlugin(mine.held.plugin);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    expect((removed.data.kept as Record<string, unknown>).connector).toEqual({
      source: mine.held.source,
      state: false,
      agreements: 1,
      purged_links: 1,
    });
    await purge(during);
    const again = await owner.installPlugin(mine.held.bundle);
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    const next = await successor(mine);
    expect(await links(next, [before, during])).toEqual({
      [before]: "record-1",
    });
    expect((await listed(next)).map((row) => row.item_id)).toEqual([before]);

    const cleared = await owner.deleteConnectorState(next.id);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(await listed(next)).toEqual([]);
    const audited = await owner.listAudit({
      resource_id: next.id,
      action: "connector_state.delete",
    });
    expect(audited.data.data.map((row) => row.details)).toEqual([
      {
        source: mine.held.source,
        state: false,
        agreements: 0,
        purged_links: 1,
      },
    ]);
  });
});

describe("purged links in an archive", () => {
  interface Line {
    connector_agreement?: { item_id: string; link: string | null };
    connector_purged_link?: Record<string, unknown>;
  }

  const archiveOf = (id: string, lines: unknown[], counted = true) =>
    editLineFile(
      itemsArchive(
        [
          {
            id,
            type: "core.note",
            source: "purged-links",
            properties: { title: "carried" },
          },
        ],
        [],
        [],
        (manifest) => ({
          ...manifest,
          ...(counted && { connector_purged_link_count: 0 }),
        }),
      ),
      "instance",
      () => ndjson(lines),
    );

  it(
    "carries them, and restores them into another instance marked and out of the lookup, with no purge in its log",
    async ({ signal }) => {
      const mine = await connector("archived");
      const [live, purged] = [await note(), await note()];
      await agree(mine, { [live]: "record-1", [purged]: "record-2" });
      await purge(purged);
      const kept = (await looked(mine, [purged])).purged[0]!;
      // Its source is then free for the connector the other instance is given.
      await mine.held.remove();
      const archive = await owner.exportArchive();
      expect(archive.status).toBe(200);
      const lines = archiveLines<Line>(archive.data, "instance");
      expect(
        lines.flatMap((line) =>
          line.connector_purged_link?.source === mine.held.source
            ? [line.connector_purged_link]
            : [],
        ),
      ).toEqual([{ source: mine.held.source, ...kept }]);
      expect(archiveManifest(archive.data).connector_purged_link_count).toBe(
        lines.filter((line) => line.connector_purged_link !== undefined).length,
      );
      const reader = await clientsFor(server).working.exportArchive();
      expect(
        archiveLines<Line>(reader.data, "instance").filter(
          (line) => line.connector_purged_link !== undefined,
        ),
      ).toEqual([]);

      const copy = await bootFreshServer("purged-links-restored", DISK_ONLY);
      const there = clientsFor(copy).local;
      const restored = await there.restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.connector_purged_links_added).toBe(
        archiveManifest(archive.data).connector_purged_link_count,
      );
      expect(restored.data.connector_purged_links_skipped).toBe(0);
      const theirs = await connector("restored", mine.held.source, copy);

      const read = await looked(theirs, [live, purged]);
      expect(read.data.map((row) => [row.item_id, row.link])).toEqual([
        [live, "record-1"],
      ]);
      expect(read.purged).toEqual([]);
      const listing = await listed(theirs);
      expect(listing).toEqual([
        { ...kept, restored_at: expect.stringMatching(ISO) },
      ]);

      // The witness: a purge made there is in its log and its lookup.
      await purge(live, await everythingClient(copy));
      const { events } = await withStream(
        copy.apiUrl,
        copy.workingKey,
        { lastEventId: "0" },
        (stream) =>
          collectUntil(
            stream,
            (seen) => seen.some((event) => event.event === "item.purged"),
            "the purge made there",
            signal,
          ),
      );
      expect(
        events
          .filter((event) => event.event === "item.purged")
          .map((event) => (event.data as { item: { id: string } }).item.id),
      ).toEqual([live]);
      expect(await links(theirs, [live, purged])).toEqual({
        [live]: "record-1",
      });

      const cleared = await theirs.client.writeConnectorAgreements(theirs.id, {
        process: theirs.process,
        clear: [purged],
      });
      expect(cleared.data).toEqual({ written: 0, cleared: 1, skipped: [] });
      expect((await listed(theirs)).map((row) => row.item_id)).toEqual([live]);
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );

  it("restores one only where the instance holds neither the item nor a purged link of its own, and drops one for an item the archive brings back", async () => {
    const mine = await connector("merged");
    const [stands, own, gone, back] = [
      await note(),
      await note(),
      uuidv7(),
      await note(),
    ];
    await agree(mine, { [own]: "own", [back]: "own too" });
    await purge(own);
    await purge(back);
    const source = mine.held.source;
    const line = (item_id: string) => ({
      connector_purged_link: {
        source,
        item_id,
        link: "archived",
        purged_at: "2026-01-02T03:04:05.678Z",
      },
    });
    const restored = await clientsFor(server).local.restoreArchive(
      archiveOf(back, [stands, own, gone, back].map(line)),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({
      imported: 1,
      connector_purged_links_added: 1,
      connector_purged_links_skipped: 3,
    });
    expect(
      (await listed(mine)).map((row) => [
        row.item_id,
        row.link,
        row.restored_at === null,
      ]),
    ).toEqual([
      [gone, "archived", false],
      [own, "own", true],
    ]);
    expect(await links(mine, [stands, own, gone, back])).toEqual({
      [own]: "own",
    });
  });

  it("refuses a line that lacks a field, holds a link no agreement can hold, or that the manifest does not count, and restores nothing", async () => {
    const id = uuidv7();
    const whole = {
      source: "damaged",
      item_id: uuidv7(),
      link: "record-1",
      purged_at: "2026-01-02T03:04:05.678Z",
    };
    const { local } = clientsFor(server);
    const agreement = {
      source: "damaged",
      item_id: id,
      waiting: false,
      record: {},
      link: "record-1",
    };
    for (const [line, counted] of [
      [{ connector_purged_link: { ...whole, source: "" } }, true],
      [{ connector_purged_link: { ...whole, item_id: "not an id" } }, true],
      [{ connector_purged_link: { ...whole, link: "" } }, true],
      [{ connector_purged_link: { ...whole, link: "\u0000abc" } }, true],
      [{ connector_purged_link: { ...whole, purged_at: "yesterday" } }, true],
      [{ connector_purged_link: whole }, false],
      [{ connector_agreement: { ...agreement, link: "\u0000abc" } }, true],
    ] as const) {
      const refused = await local.restoreArchive(
        archiveOf(id, [line], counted),
      );
      expect(refused.status, JSON.stringify([line, counted])).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect((await owner.getItem(id)).status).toBe(404);
    }
    // The witness: the same archive with its lines whole restores.
    const taken = await local.restoreArchive(
      archiveOf(id, [
        { connector_purged_link: whole },
        { connector_agreement: agreement },
      ]),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });
});
