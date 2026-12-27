import { randomBytes } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import {
  archiveLines,
  blobHash,
  editLineFile,
  itemsArchive,
  ndjson,
  type LineFile,
} from "../../utils/archive.js";
import { fresh, installed, local } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY, everythingClient } from "../../utils/own-blob-server.js";
import {
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";
import { signedInApp } from "../../utils/signed-in.js";
import { serverRssMiB } from "../../utils/server-memory.js";
import { diskHolds } from "../../utils/store-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Boots a server of its own: connectors and backups are the instance's.
let server: FreshServer;
let everything: MarfaClient;
let connector: RegisteredConnector;
const PROCESS = "records";
const BACKUPS_ONLY = "backups.manage";
const WITH_CONNECTORS = "backups.manage connectors.manage";
/** What the command line's sign-in asks for that a restore can need. */
const OWNER =
  "*:write app.*:write edge.*:write metadata:write schema.write connectors.manage config.manage backups.manage";

beforeAll(async () => {
  server = await bootFreshServer("restore-connector-records", {
    ...DISK_ONLY,
    MARFA_BACKUP_PATH: tempFolder("marfa-restore-records-"),
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
  });
  everything = await everythingClient(server);
  connector = await connectorOn(server, "restore-records", {
    keyChanges: { type_permissions: { "core.note": "write" } },
  });
  const held = await connector.client.takeConnectorHold(connector.id, PROCESS);
  expect(held.status, JSON.stringify(held.error)).toBe(200);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(() => server?.stop(), FRESH_SERVER_TIMEOUT_MS);

const app = (scope: string, on = server) => signedInApp(on, scope);

async function note(title: string): Promise<string> {
  const made = await everything.createItem({
    type: "core.note",
    properties: { title },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

const stateLine = (source: string, state: Record<string, unknown> = {}) => ({
  connector_state: { source, state },
});

const agreementLine = (
  source: string,
  item_id: string,
  record: Record<string, unknown> = { link: "record-1" },
) => ({ connector_agreement: { source, item_id, waiting: true, record } });

function archiveWith(lines: (id: string) => unknown[]): {
  archive: Uint8Array;
  id: string;
  hash: string;
} {
  const data = new Uint8Array(randomBytes(48));
  const [id, hash] = [uuidv7(), blobHash(data)];
  const archive = editLineFile(
    itemsArchive(
      [
        {
          id,
          type: "core.file",
          source: "restore-records",
          properties: { blob_ref: hash, mime_type: "text/plain" },
        },
      ],
      [{ data, mime_type: "text/plain" }],
      [],
      (manifest) => ({ ...manifest, connector_purged_link_count: 0 }),
    ),
    "instance",
    () => ndjson(lines(id)),
  );
  return { archive, id, hash };
}

function expectRefused(
  answer: { status: number; error?: unknown },
  states: string[],
  agreements: string[],
  types: string[] = [],
  purgedLinks: string[] = [],
): void {
  expect(answer.status, JSON.stringify(answer.error)).toBe(403);
  const { error } = answer.error as {
    error: { code: string; details?: Record<string, unknown> };
  };
  expect(error.code).toBe("forbidden");
  expect(error.details).toEqual({
    required_scope: "connectors.manage",
    plugins: [],
    connector_settings: [],
    connector_mappings: [],
    connector_states: states,
    connector_agreements: agreements,
    connector_purged_links: purgedLinks,
    connector_types: types,
  });
}

async function expectNothingWritten(id: string, hash: string): Promise<void> {
  expect((await everything.getItem(id)).status).toBe(404);
  expect((await everything.headBlob(hash)).status).toBe(404);
  expect(await diskHolds(server.controlSocket, hash)).toBe(false);
}

async function agreedOn(ids: string[]): Promise<Record<string, unknown>> {
  const read = await connector.client.lookupConnectorAgreements(
    connector.id,
    ids,
  );
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return Object.fromEntries(
    read.data.data.map((held) => [held.item_id, held.record]),
  );
}

async function agree(item_id: string, record: Record<string, unknown>) {
  const set = await connector.client.writeConnectorAgreements(connector.id, {
    process: PROCESS,
    set: [{ item_id, waiting: false, record }],
  });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
}

describe("a restore's connector state and agreements, and connectors.manage", () => {
  it("refuses an app without connectors.manage an archive that would store a connector's state, writing no item, file or state, which an app holding it restores", async () => {
    const source = `state-${fresh()}`;
    const held = archiveWith(() => [stateLine(source)]);
    const plain = await app(BACKUPS_ONLY);
    expectRefused(await plain.restoreArchive(held.archive), [source], []);
    await expectNothingWritten(held.id, held.hash);

    const restored = await (
      await app(WITH_CONNECTORS)
    ).restoreArchive(held.archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    // The witness that the refusal stored no state: this restore still found none.
    expect(restored.data.connector_states_added).toBe(1);
    expect((await everything.headBlob(held.hash)).status).toBe(200);
  });

  it("refuses an app without connectors.manage an archive that would store an agreement for an item the archive carries, writing no item, file or agreement, which an app holding it restores", async () => {
    const held = archiveWith((id) => [agreementLine(connector.source, id)]);
    const plain = await app(BACKUPS_ONLY);
    expectRefused(
      await plain.restoreArchive(held.archive),
      [],
      [connector.source],
    );
    await expectNothingWritten(held.id, held.hash);

    const restored = await (
      await app(WITH_CONNECTORS)
    ).restoreArchive(held.archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.connector_agreements_added).toBe(1);
    expect((await everything.headBlob(held.hash)).status).toBe(200);
  });

  it("refuses an app without connectors.manage an archive that would store an agreement for an item the instance holds and the archive does not carry", async () => {
    const item = await note("held, with no agreement");
    const held = archiveWith(() => [
      agreementLine(connector.source, item, { link: "archived" }),
    ]);
    const refused = await (
      await app(BACKUPS_ONLY)
    ).restoreArchive(held.archive);
    expectRefused(refused, [], [connector.source]);
    expect(await agreedOn([item])).toEqual({});
    await expectNothingWritten(held.id, held.hash);

    const restored = await (
      await app(WITH_CONNECTORS)
    ).restoreArchive(held.archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(await agreedOn([item])).toEqual({ [item]: { link: "archived" } });
  });

  it("restores for an app without connectors.manage an archive whose states and agreements the instance holds, or whose agreements name an item neither holds, and changes none", async () => {
    const item = await note("held, with its agreement");
    const state = await connector.client.replaceConnectorState(connector.id, {
      process: PROCESS,
      state: { cursor: "held" },
    });
    expect(state.status, JSON.stringify(state.error)).toBe(200);
    await agree(item, { link: "held" });

    const held = archiveWith(() => [
      stateLine(connector.source, { cursor: "archived" }),
      agreementLine(connector.source, item, { link: "archived" }),
      agreementLine(connector.source, uuidv7()),
    ]);
    const restored = await (
      await app(BACKUPS_ONLY)
    ).restoreArchive(held.archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({
      imported: 1,
      connector_states_added: 0,
      connector_states_skipped: 1,
      connector_agreements_added: 0,
      connector_agreements_skipped: 2,
    });
    expect(await agreedOn([item])).toEqual({ [item]: { link: "held" } });
    const kept = await connector.client.getConnectorState(connector.id);
    expect(kept.data.state).toEqual({ cursor: "held" });
  });

  it("refuses an app without connectors.manage an archive that would store a purged link, and restores one whose purged links are of items the archive carries or of ones the instance has kept", async () => {
    const purged = uuidv7();
    const held = (...of: ((id: string) => string)[]) =>
      archiveWith((id) =>
        of.map((named) => ({
          connector_purged_link: {
            source: connector.source,
            item_id: named(id),
            link: "record-1",
            purged_at: "2026-01-02T03:04:05.678Z",
          },
        })),
      );
    const adding = held(
      (id) => id,
      () => purged,
    );
    expectRefused(
      await (await app(BACKUPS_ONLY)).restoreArchive(adding.archive),
      [],
      [],
      [],
      [connector.source],
    );
    await expectNothingWritten(adding.id, adding.hash);
    const listed = async () =>
      (await connector.client.listPurgedLinks(connector.id)).data.data.map(
        (row) => row.item_id,
      );
    expect(await listed()).toEqual([]);

    const restored = await (
      await app(WITH_CONNECTORS)
    ).restoreArchive(adding.archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(await listed()).toEqual([purged]);
    const again = held(
      (id) => id,
      () => purged,
    );
    const repeated = await (
      await app(BACKUPS_ONLY)
    ).restoreArchive(again.archive);
    expect(repeated.status, JSON.stringify(repeated.error)).toBe(200);
    expect(repeated.data).toMatchObject({
      imported: 1,
      connector_purged_links_added: 0,
      connector_purged_links_skipped: 2,
    });
  });

  it("stores no purged link of an item the archive carries, though the instance holds that item under another ID and the archive's own is not written", async () => {
    const [source, source_id, id] = [`moved-${fresh()}`, fresh(), uuidv7()];
    const writer = await local(server).createKey({ label: source, source });
    expect(writer.status, JSON.stringify(writer.error)).toBe(201);
    const held = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: writer.data.key,
    }).createItem({
      type: "core.note",
      source_id,
      properties: { title: "held under another ID" },
    });
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    const purgedLink = {
      source: `planted-${fresh()}`,
      item_id: id,
      link: "record-1",
      purged_at: "2026-01-02T03:04:05.678Z",
    };
    const archive = editLineFile(
      itemsArchive(
        [
          {
            id,
            type: "core.note",
            source,
            source_id,
            properties: { title: "archived" },
          },
        ],
        [],
        [],
        (manifest) => ({ ...manifest, connector_purged_link_count: 0 }),
      ),
      "instance",
      () => ndjson([{ connector_purged_link: purgedLink }]),
    );
    for (const scope of [BACKUPS_ONLY, WITH_CONNECTORS]) {
      const restored = await (await app(scope)).restoreArchive(archive);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({
        imported: 0,
        duplicates: 1,
        connector_purged_links_added: 0,
        connector_purged_links_skipped: 1,
      });
      expect((await everything.getItem(id)).status).toBe(404);
    }
    const kept = archiveLines(
      (await everything.exportArchive()).data,
      "instance",
    ).flatMap((line) =>
      "connector_purged_link" in line ? [line.connector_purged_link] : [],
    );
    expect(kept).not.toContainEqual(purgedLink);
  });

  it("names each source once, in order, and at most 100 sources of agreements", async () => {
    const run = fresh();
    const source = (at: number) => `many-${run}-${String(at).padStart(3, "0")}`;
    const many = Array.from({ length: 130 }, (_, at) => source(at));
    const held = archiveWith((id) => [
      stateLine(source(1)),
      stateLine(source(0)),
      ...many.flatMap((named) => [
        agreementLine(named, id),
        agreementLine(named, id),
      ]),
    ]);
    const refused = await (
      await app(BACKUPS_ONLY)
    ).restoreArchive(held.archive);
    expectRefused(refused, [source(0), source(1)], many.slice(0, 100));
  });

  it("holds a backup restore to the same rule: it restores while the instance holds the backup's agreements, and needs connectors.manage once one is gone", async () => {
    const item = await note("agreed in the backup");
    await agree(item, { link: "backed up" });
    const ran = await everything.runBackup();
    expect(ran.status, JSON.stringify(ran.error)).toBe(200);
    const { instance_id, name } = ran.data.backup;

    const same = await (
      await app(BACKUPS_ONLY)
    ).restoreBackup(instance_id, name);
    expect(same.status, JSON.stringify(same.error)).toBe(200);
    expect(same.data.connector_agreements_added).toBe(0);

    const cleared = await connector.client.writeConnectorAgreements(
      connector.id,
      { process: PROCESS, clear: [item] },
    );
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    const refused = await (
      await app(BACKUPS_ONLY)
    ).restoreBackup(instance_id, name);
    expectRefused(refused, [], [connector.source]);
    expect(await agreedOn([item])).toEqual({});

    const restored = await (
      await app(WITH_CONNECTORS)
    ).restoreBackup(instance_id, name);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(await agreedOn([item])).toEqual({ [item]: { link: "backed up" } });
  });

  it("holds a bounded amount of memory while it judges a large agreements section", async () => {
    const LINES = 200;
    const BOUND_MIB = 64;
    const pad = "x".repeat(700_000);
    const held = archiveWith(() =>
      Array.from({ length: LINES }, () =>
        agreementLine(connector.source, uuidv7(), { pad }),
      ),
    );
    const plain = await app(BACKUPS_ONLY);
    const before = serverRssMiB(server.stateDir);
    let peak = before;
    const watching = setInterval(() => {
      peak = Math.max(peak, serverRssMiB(server.stateDir));
    }, 25);
    try {
      const restored = await plain.restoreArchive(held.archive);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.connector_agreements_skipped).toBe(LINES);
    } finally {
      clearInterval(watching);
    }
    // The section is 134 MiB of text, so holding it whole would pass the bound.
    expect(peak - before).toBeLessThan(BOUND_MIB);
  }, 120_000);
});

describe("a restore's items that a connector acts on, and connectors.manage", () => {
  const linkedType = (id: string) => ({
    id,
    label: "Record",
    description: "A record a service holds.",
    fields: { title: { type: "string" }, record_id: { type: "string" } },
    link_field: "record_id",
  });
  const line = (type: string, source?: string) => ({
    id: uuidv7(),
    type,
    ...(source !== undefined && { source }),
    properties: { title: "Planted", record_id: `record-${fresh()}` },
  });
  const sent = (
    items: ReturnType<typeof line>[],
    types: Record<string, unknown>[] = [],
  ) => itemsArchive(items as never, [], types);

  async function restores(scope: string, archive: Uint8Array) {
    const answer = await (await app(scope)).restoreArchive(archive);
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    return answer.data;
  }

  it("refuses an app that may not write the type an item of a type with a link_field the instance lacks, whatever its source, and restores it for one that may or that holds connectors.manage", async () => {
    const type = `linked${fresh()}.record`;
    const made = await everything.registerType(linkedType(type) as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const plain = await app(BACKUPS_ONLY);
    const witness = line("core.note", "elsewhere");
    for (const source of ["elsewhere", undefined]) {
      const item = line(type, source);
      const archive = sent([witness, item]);
      expectRefused(await plain.restoreArchive(archive), [], [], [type]);
      expect((await everything.getItem(item.id)).status).toBe(404);
      expect((await everything.getItem(witness.id)).status).toBe(404);
    }
    expect(await restores(BACKUPS_ONLY, sent([witness]))).toMatchObject({
      imported: 1,
    });
    const [written, managed] = [line(type), line(type)];
    expect(
      await restores(`${type}:write ${BACKUPS_ONLY}`, sent([written])),
    ).toMatchObject({ imported: 1 });
    expect(await restores(WITH_CONNECTORS, sent([managed]))).toMatchObject({
      imported: 1,
    });

    // What the instance holds, by its ID or by its link, the restore would not write.
    const relinked = { ...written, id: uuidv7() };
    for (const held of [written, managed, relinked]) {
      expect(await restores(BACKUPS_ONLY, sent([held]))).toMatchObject({
        imported: 0,
        duplicates: 1,
      });
    }
  });

  it("refuses it where the archive registers the type, and registers nothing", async () => {
    const type = `linked${fresh()}.record`;
    const { link_field: _, ...unlinked } = linkedType(type);
    const plain = await app(BACKUPS_ONLY);
    expectRefused(
      await plain.restoreArchive(sent([line(type)], [linkedType(type)])),
      [],
      [],
      [type],
    );
    expect((await everything.getType(type)).status).toBe(404);
    expect(
      await restores(BACKUPS_ONLY, sent([line(type)], [unlinked])),
    ).toMatchObject({ imported: 1, types_registered: 1 });
  });

  it("asks nothing for a type the instance holds with no link_field, whatever the archive's own definition names", async () => {
    const type = `linked${fresh()}.record`;
    const { link_field: _, ...unlinked } = linkedType(type);
    const made = await everything.registerType(unlinked as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect(
      await restores(
        BACKUPS_ONLY,
        sent([line(type)], [linkedType(type) as never]),
      ),
    ).toMatchObject({ imported: 1, types_kept: [type] });
  });

  it("restores an item of a type with a link_field under a root no plugin's type sits under, from an archive and from a backup, for an app that may not write the type", async () => {
    const type = `user.linked${fresh()}`;
    const made = await everything.registerType(linkedType(type) as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const book = await everything.createItem({
      type,
      properties: { title: "Book", record_id: `record-${fresh()}` },
    });
    expect(book.status, JSON.stringify(book.error)).toBe(201);
    const { id } = book.data.item;
    const ran = await everything.runBackup();
    expect(ran.status, JSON.stringify(ran.error)).toBe(200);
    const { instance_id, name } = ran.data.backup;
    expect((await everything.deleteItem(id)).status).toBe(200);
    expect((await everything.purgeItem(id)).status).toBe(200);

    const restored = await (
      await app(BACKUPS_ONLY)
    ).restoreBackup(instance_id, name);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect((await everything.getItem(id)).status).toBe(200);

    const held = `user.linked${fresh()}`;
    expect(
      await restores(
        BACKUPS_ONLY,
        sent([line(type), line(held)], [linkedType(held)]),
      ),
    ).toMatchObject({ imported: 2, types_registered: 1 });
  });

  it("refuses an item on a type a two-way connector's mapping names where the connector reaches it, and no other item of that type", async () => {
    const plugin = await installed(everything, (bundle, held) => {
      const [issue, comment] = bundle.types;
      issue.fields.number = { type: "string" };
      issue.link_field = "number";
      comment.link_field = "author";
      bundle.connector.kinds = [
        { name: "issue", type: held.issue, direction: "both" },
        { name: "comment", type: held.comment, direction: "in" },
      ];
    });
    const mapped = async (version: number, owner_items: boolean) => {
      const saved = await everything.saveConnectorMapping(plugin.name, {
        version,
        kinds: {
          issue: { target_type: "core.task", owner_items },
          comment: { target_type: "core.bookmark" },
        },
      });
      expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    };
    const plain = await app(BACKUPS_ONLY);
    const writer = await app(`core.task:write ${BACKUPS_ONLY}`);
    const refuses = async (client: MarfaClient, source: string) =>
      expectRefused(
        await client.restoreArchive(sent([line("core.task", source)])),
        [],
        [],
        ["core.task"],
      );
    const takes = async (scope: string, type: string, source: string) =>
      expect(await restores(scope, sent([line(type, source)]))).toMatchObject({
        imported: 1,
      });

    await takes(BACKUPS_ONLY, "core.task", plugin.source);
    await mapped(0, false);
    await refuses(plain, plugin.source);
    // By its own doors an app writes only under its own source.
    await refuses(writer, plugin.source);
    await takes(WITH_CONNECTORS, "core.task", plugin.source);
    await takes(BACKUPS_ONLY, "core.task", "elsewhere");

    await mapped(1, true);
    await refuses(plain, "elsewhere");
    await takes(`core.task:write ${BACKUPS_ONLY}`, "core.task", "elsewhere");
  });
});

describe("a restore's plugin record, and write on each type of its connector's kinds", () => {
  const scoped = (...types: string[]) =>
    app([...types.map((type) => `${type}:write`), WITH_CONNECTORS].join(" "));

  function expectNoWrite(
    answer: { status: number; error?: unknown },
    plugin: string,
    type: string,
  ): void {
    expect(answer.status, JSON.stringify(answer.error)).toBe(403);
    expect(answer.error).toMatchObject({
      error: {
        code: "type_not_permitted",
        details: { plugin, grant: { kind: "type", name: type } },
      },
    });
  }

  it("refuses an app that may not write one of them, whether the instance holds the type or not, storing nothing, and restores the record for an app that may write each", async () => {
    for (const deleted of [false, true]) {
      const plugin = await installed(everything);
      const kept = await everything.createItem({
        type: plugin.issue,
        properties: { title: "The owner's issue" },
      });
      expect(kept.status, JSON.stringify(kept.error)).toBe(201);
      const archive = editLineFile(
        (await everything.exportArchive()).data,
        "instance",
        (text) =>
          text
            .split("\n")
            .filter((held) => held.includes(plugin.source))
            .map((held) => `${held}\n`)
            .join(""),
      );
      const one = await scoped(plugin.issue);
      const other = await scoped(plugin.comment);
      const each = await scoped(plugin.issue, plugin.comment);
      expect((await everything.removePlugin(plugin.name)).status).toBe(200);
      const types = [plugin.issue, plugin.comment];
      if (deleted) {
        for (const type of types) {
          expect((await everything.deleteType(type, true)).status).toBe(200);
        }
      }

      expectNoWrite(
        await one.restoreArchive(archive),
        plugin.name,
        plugin.comment,
      );
      expectNoWrite(
        await other.restoreArchive(archive),
        plugin.name,
        plugin.issue,
      );
      expect((await everything.getPlugin(plugin.name)).status).toBe(404);
      expect((await everything.getType(plugin.issue)).status).toBe(
        deleted ? 404 : 200,
      );

      const restored = await each.restoreArchive(archive);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({
        plugins_added: 1,
        types_registered: deleted ? 2 : 0,
      });
      const again = await one.restoreArchive(archive);
      expect(again.status, JSON.stringify(again.error)).toBe(200);
      expect(again.data).toMatchObject({ plugins_added: 0 });
    }
  });

  it("holds a backup restore to the same rule", async () => {
    const plugin = await installed(everything);
    const ran = await everything.runBackup();
    expect(ran.status, JSON.stringify(ran.error)).toBe(200);
    const { instance_id, name } = ran.data.backup;
    const one = await scoped(plugin.comment);
    const each = await scoped(plugin.issue, plugin.comment);
    expect((await everything.removePlugin(plugin.name)).status).toBe(200);
    expectNoWrite(
      await one.restoreBackup(instance_id, name),
      plugin.name,
      plugin.issue,
    );
    expect((await everything.getPlugin(plugin.name)).status).toBe(404);
    const restored = await each.restoreBackup(instance_id, name);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({ plugins_added: 1 });
  });

  it("refuses an app that may not write an edge type its bundle brings, from an archive and from a backup, storing nothing, and restores the record for an app that may", async () => {
    const edge_type = `cites-${fresh()}`;
    const plugin = await installed(everything, (bundle) => {
      bundle.edge_types = [{ id: edge_type, cardinality: "many-to-many" }];
      bundle.connector.edge_types = [edge_type];
    });
    const ran = await everything.runBackup();
    expect(ran.status, JSON.stringify(ran.error)).toBe(200);
    const { instance_id, name } = ran.data.backup;
    const archive = (await everything.exportArchive()).data;
    const restores: ((
      client: MarfaClient,
    ) => ReturnType<MarfaClient["restoreArchive"]>)[] = [
      (client) => client.restoreArchive(archive),
      (client) => client.restoreBackup(instance_id, name),
    ];
    const types = `${plugin.issue}:write ${plugin.comment}:write`;
    const without = await app(`${types} ${WITH_CONNECTORS}`);
    const having = await app(
      `${types} edge.${edge_type}:write ${WITH_CONNECTORS}`,
    );
    for (const restore of restores) {
      expect((await everything.removePlugin(plugin.name)).status).toBe(200);
      const refused = await restore(without);
      expect(refused.status, JSON.stringify(refused.data)).toBe(403);
      expect(refused.error?.error).toMatchObject({
        code: "edge_type_not_permitted",
        details: { plugin: plugin.name, edge_type },
      });
      expect((await everything.getPlugin(plugin.name)).status).toBe(404);
      const restored = await restore(having);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data).toMatchObject({ plugins_added: 1 });
    }
  });
});

describe("the owner's own archive", () => {
  it(
    "restores whole with the command line's scopes into a new instance, and with them or by the local command over the one that wrote it",
    async () => {
      const [parent, child] = [await note("parent"), await note("child")];
      const drawn = await everything.createEdge({
        from_id: parent,
        to_id: child,
        edge_type: "parent-of",
      });
      expect(drawn.status, JSON.stringify(drawn.error)).toBe(201);
      const edge = drawn.data.edge.id;
      await agree(child, { link: "own" });
      const exported = await everything.exportArchive({ state: "any" });
      expect(exported.status).toBe(200);
      const lines = (kind: string) =>
        archiveLines(exported.data, "instance").filter((line) => kind in line)
          .length;

      // Booted here, so a second try restores into an empty instance too.
      const destination = await bootFreshServer(
        "restore-connector-records-destination",
        DISK_ONLY,
      );
      try {
        const moved = await (
          await app(OWNER, destination)
        ).restoreArchive(exported.data);
        expect(moved.status, JSON.stringify(moved.error)).toBe(200);
        expect(moved.data).toMatchObject({
          duplicates: 0,
          edges_skipped: 0,
          connector_states_added: lines("connector_state"),
          connector_agreements_added: lines("connector_agreement"),
        });
        expect(lines("connector_agreement")).toBeGreaterThan(0);
        const there = await (
          await everythingClient(destination)
        ).exportArchive({ state: "any" });
        // Each sign-in is an item of its own, which a restore revokes.
        const kept = (archive: Uint8Array, file: LineFile) =>
          archiveLines(archive, file).filter(
            (line) => !JSON.stringify(line).includes('"system.connection"'),
          );
        for (const file of ["items", "versions", "edges", "rows"] as const) {
          expect(kept(there.data, file), file).toEqual(
            kept(exported.data, file),
          );
        }
      } finally {
        await destination.stop();
      }

      for (const owner of [await app(OWNER), local(server)]) {
        expect((await everything.deleteItem(child)).status).toBe(200);
        expect((await everything.purgeItem(child)).status).toBe(200);
        expect((await everything.getEdge(edge)).status).toBe(404);
        const again = await owner.restoreArchive(exported.data);
        expect(again.status, JSON.stringify(again.error)).toBe(200);
        expect(again.data).toMatchObject({
          imported: 1,
          edges_imported: 1,
          connector_agreements_added: 1,
        });
        expect((await everything.getEdge(edge)).status).toBe(200);
        expect(await agreedOn([child])).toEqual({ [child]: { link: "own" } });
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
