import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  type ConnectorPlugin,
  type MintedKey,
  connectorKey,
  fresh,
  installed,
  mint,
  onTickets,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { endedExport, exported, startExport } from "../../utils/transfers.js";

// A server of its own: each count is of the items this file writes.
let server: FreshServer;
let owner: MarfaClient;
let ownerSource: string;

beforeAll(async () => {
  server = await bootFreshServer("transfers-export-mapped");
  ownerSource = `owner-${fresh()}`;
  owner = (
    await mint(
      server,
      ownerSource,
      ["schema.write", "connectors.manage", "keys.manage"],
      { "*": "write" },
    )
  ).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Synced {
  plugin: ConnectorPlugin;
  key: MintedKey;
  choose: (entry: Record<string, unknown>) => Promise<void>;
}

async function synced(): Promise<Synced> {
  const plugin = await installed(owner, (bundle) => {
    bundle.connector.kinds[0].direction = "both";
  });
  const key = await connectorKey(server, plugin, {
    type_permissions: {
      [`${plugin.source}.*`]: "write",
      "system.view": "read",
    },
  });
  let version = 0;
  const choose = async (entry: Record<string, unknown>) => {
    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, version, entry),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    version += 1;
  };
  await choose({});
  return { plugin, key, choose };
}

async function made(by: MarfaClient, type: string, title: string) {
  const created = await by.createItem({
    type,
    properties: { title, reporter: "someone" },
    tags: [title],
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item;
}

function rows(text: string | undefined): { title: string; tags: string[] }[] {
  return (text ?? "")
    .trim()
    .split("\n")
    .filter((line) => line !== "")
    .map((line) => JSON.parse(line) as { title: string; tags: string[] })
    .sort((a, b) => a.title.localeCompare(b.title));
}

async function listedIds(by: MarfaClient, type: string): Promise<string[]> {
  const page = await by.listItems({ type, limit: 100 });
  expect(page.status, JSON.stringify(page.error)).toBe(200);
  return page.data.data.map((item) => item.id).sort();
}

describe("an export by a key that reads a type only through its connector's mapping", () => {
  it("exports only its own items of the mapped type, by type and by view, never the owner's it lists, where the owner's key exports both", async ({
    signal,
  }) => {
    const { plugin, key, choose } = await synced();
    await choose({ owner_items: true });
    const mine = await made(key.client, plugin.ticket, "mine");
    const theirs = await made(owner, plugin.ticket, "theirs");

    // The witness: the mapping opens the owner's item, so the key lists both.
    expect(await listedIds(key.client, plugin.ticket)).toEqual(
      [mine.id, theirs.id].sort(),
    );
    const fetched = await key.client.bulkGet(
      [mine.id, theirs.id],
      ["metadata"],
    );
    expect(fetched.status, JSON.stringify(fetched.error)).toBe(200);
    expect(fetched.data.data.map((item) => item.id).sort()).toEqual(
      [mine.id, theirs.id].sort(),
    );
    const stats = await key.client.rawRequest<Record<string, number>>(
      `/items/stats?type=${plugin.ticket}&by=source`,
    );
    expect(stats.status, JSON.stringify(stats.error)).toBe(200);
    expect(stats.data).toEqual({ [plugin.source]: 1, [ownerSource]: 1 });

    const byType = await exported(
      key.client,
      { type: plugin.ticket, format: "jsonl" },
      signal,
    );
    expect(byType.transfer.phase, JSON.stringify(byType.transfer.error)).toBe(
      "completed",
    );
    expect(byType.transfer.withheld).toBeUndefined();
    expect(byType.transfer.report).toMatchObject({ records: 1, in_bin: 0 });
    expect(rows(byType.text)).toEqual([
      expect.objectContaining({ title: "mine", tags: ["mine"] }),
    ]);
    const whole = await exported(
      owner,
      { type: plugin.ticket, format: "jsonl" },
      signal,
    );
    expect(rows(whole.text).map((row) => row.title)).toEqual([
      "mine",
      "theirs",
    ]);

    const elsewhere = `user.elsewhere${fresh()}`;
    const registered = await owner.registerType({
      id: elsewhere,
      fields: { title: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const hidden = await owner.createItem({
      type: elsewhere,
      properties: { title: "elsewhere" },
    });
    expect(hidden.status, JSON.stringify(hidden.error)).toBe(201);
    const view = await owner.createView({
      title: "Tickets and more",
      query: { types: [plugin.ticket, elsewhere] },
      group: { by: "source" },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const viewId = view.data.item.id;
    const ownerView = await owner.listViewItems(viewId, { limit: 100 });
    expect(ownerView.data.data.map((item) => item.id)).toContain(
      hidden.data.item.id,
    );
    const keyView = await key.client.listViewItems(viewId, { limit: 100 });
    expect(keyView.status, JSON.stringify(keyView.error)).toBe(200);
    expect(keyView.data.data.map((item) => item.id).sort()).toEqual(
      [mine.id, theirs.id].sort(),
    );
    const groups = await key.client.listViewGroups(viewId);
    expect(groups.status, JSON.stringify(groups.error)).toBe(200);
    expect(
      groups.data.groups.sort((a, b) =>
        String(a.key).localeCompare(String(b.key)),
      ),
    ).toEqual(
      [
        { key: ownerSource, count: 1 },
        { key: plugin.source, count: 1 },
      ].sort((a, b) => a.key.localeCompare(b.key)),
    );

    const byView = await exported(
      key.client,
      { view: viewId, format: "jsonl" },
      signal,
    );
    expect(byView.transfer.phase, JSON.stringify(byView.transfer.error)).toBe(
      "completed",
    );
    expect(byView.transfer.withheld).toBeUndefined();
    expect(rows(byView.text)).toEqual([
      expect.objectContaining({ title: "mine", tags: ["mine"] }),
    ]);
    // The witness that the view holds the other type: the owner's export of it sees two types.
    const ownerByView = await exported(
      owner,
      { view: viewId, format: "jsonl" },
      signal,
    );
    expect(ownerByView.transfer.phase).toBe("failed");
    expect(ownerByView.transfer.error?.message).toContain(elsewhere);
  });

  it("answers its export withheld with no file once the mapping no longer reads the type, and whole again once it does", async ({
    signal,
  }) => {
    const { plugin, key, choose } = await synced();
    await made(key.client, plugin.ticket, "mine");
    const { transfer } = await exported(
      key.client,
      { type: plugin.ticket, format: "csv" },
      signal,
    );
    expect(transfer.phase, JSON.stringify(transfer.error)).toBe("completed");
    expect((await key.client.getTransferFile(transfer.id)).status).toBe(200);

    await choose({ enabled: false });
    const withheld = await key.client.getExport(transfer.id);
    expect(withheld.status, JSON.stringify(withheld.error)).toBe(200);
    expect(withheld.data.withheld).toBe(true);
    expect(withheld.data.report).toBeUndefined();
    const refused = await key.client.getTransferFile(transfer.id);
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("transfer_file_not_found");
    const unstarted = await key.client.createExport({
      type: plugin.ticket,
      format: "csv",
    });
    expect(unstarted.status).toBe(403);
    expect(unstarted.error?.error.code).toBe("type_not_permitted");

    await choose({});
    const again = await key.client.getExport(transfer.id);
    expect(again.data.withheld).toBeUndefined();
    expect(again.data.report?.records).toBe(1);
    expect((await key.client.getTransferFile(transfer.id)).status).toBe(200);
    const restarted = await endedExport(
      key.client,
      (await startExport(key.client, { type: plugin.ticket, format: "csv" }))
        .id,
      signal,
    );
    expect(restarted.phase).toBe("completed");
  });
});
