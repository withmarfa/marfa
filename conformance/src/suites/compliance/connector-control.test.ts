import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { archiveLines } from "../../utils/archive.js";
import {
  type ConnectorPlugin,
  connectorBundle,
  connectorKey,
  fresh,
  installed,
  local,
  mint,
  paths,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

// `plugins/control-*`, `plugins/pause*`, `plugins/run-*`, `plugins/preview-*`, `archive/connector-control-not-carried`. Own servers: a plugin is the instance's, one test moves the clock, and export and restore cover the whole instance.
let server: FreshServer;
let destination: FreshServer;
let owner: MarfaClient;
let stranger: MarfaClient;

const TEN_MINUTES_MS = 10 * 60 * 1000;

beforeAll(async () => {
  [server, destination] = await Promise.all([
    bootFreshServer("connector-control"),
    bootFreshServer("connector-control-destination"),
  ]);
  owner = (
    await mint(
      server,
      "control-owner",
      [
        "schema.write",
        "connectors.manage",
        "backups.manage",
        "audit.read",
        "items.purge",
      ],
      { "*": "write" },
    )
  ).client;
  stranger = (
    await mint(server, "control-stranger", ["schema.write"], { "*": "write" })
  ).client;
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await Promise.all([server?.stop(), destination?.stop()]);
}, FRESH_SERVER_TIMEOUT_MS);

async function control(name: string, by: MarfaClient = owner) {
  const read = await by.getConnectorControl(name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

async function acted(name: string, act: "pause" | "resume" | "run") {
  const answer = await owner.controlConnector(name, act);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  if (act === "pause") {
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/pause",
      200,
      answer.data,
    );
  } else if (act === "resume") {
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/resume",
      200,
      answer.data,
    );
  } else {
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/run",
      200,
      answer.data,
    );
  }
  return answer.data;
}

async function hosted(host: MarfaClient, name: string) {
  const self = await host.connectorHostSelf();
  expect(self.status, JSON.stringify(self.error)).toBe(200);
  const entry = (self.data.connectors as Record<string, unknown>[]).find(
    (connector) => connector.plugin === name,
  );
  expect(entry).toBeDefined();
  return entry as Record<string, unknown>;
}

async function issue(own: MarfaClient, plugin: ConnectorPlugin) {
  const made = await own.createItem({
    type: plugin.issue,
    properties: { title: `issue ${fresh()}` },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item;
}

async function previewed(name: string, body: Record<string, unknown>) {
  const made = await owner.requestMappingPreview(name, body);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data;
}

function refusedForScope(answer: { status: number; error?: any }) {
  expect(answer.status).toBe(403);
  expect(answer.error?.error.code).toBe("forbidden");
  expect(answer.error?.error.details?.required_scope).toBe("connectors.manage");
}

describe("pausing and running a connector", () => {
  it("stores a pause, a resume and a run request, answering each on the connector's door and to its host", async () => {
    const plugin = await installed(owner);
    const { client: own, host } = await connectorKey(server, plugin);
    const hostId = (await host.connectorHostSelf()).data.id as string;

    const first = await owner.getConnectorControl(plugin.name);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    await expectMatchesSchema(
      "GET",
      "/plugins/{name}/connector",
      200,
      first.data,
    );
    expect(first.data).toEqual({
      plugin: plugin.name,
      source: plugin.source,
      host: hostId,
      registration: null,
      host_sandbox: null,
      paused: false,
      run_requested_at: null,
      mapping_version: 0,
      rewrites: 0,
      run_every_minutes: 15,
      run_every_minutes_default: 15,
      run_every_minutes_set: null,
      previews: 0,
      held_sources: expect.arrayContaining([plugin.source]),
    });
    expect(await hosted(host, plugin.name)).toMatchObject({
      paused: false,
      run_requested_at: null,
    });

    const registered = await own.registerConnector({ name: "Tracker" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const asConnector = await control(plugin.name, own);
    expect(asConnector.registration).toBe(registered.data.id);
    expect(await control(plugin.name)).toEqual(asConnector);

    const asked = await acted(plugin.name, "run");
    expect(asked.paused).toBe(false);
    expect(typeof asked.run_requested_at).toBe("string");
    expect(await control(plugin.name, own)).toEqual(asked);
    expect(await hosted(host, plugin.name)).toMatchObject({
      paused: false,
      run_requested_at: asked.run_requested_at,
    });

    const paused = await acted(plugin.name, "pause");
    expect(paused.paused).toBe(true);
    expect(paused.run_requested_at).toBeNull();
    expect(await hosted(host, plugin.name)).toMatchObject({
      paused: true,
      run_requested_at: null,
    });

    const refused = await owner.controlConnector(plugin.name, "run");
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("connector_paused");
    expect(await control(plugin.name)).toMatchObject({
      paused: true,
      run_requested_at: null,
    });

    const resumed = await acted(plugin.name, "resume");
    expect(resumed.paused).toBe(false);
    expect(resumed.run_requested_at).toBeNull();
    expect(await hosted(host, plugin.name)).toMatchObject({ paused: false });

    const again = await acted(plugin.name, "run");
    await server.advanceClock(1_000);
    const later = await acted(plugin.name, "run");
    expect(Date.parse(later.run_requested_at)).toBeGreaterThan(
      Date.parse(again.run_requested_at),
    );
    expect((await control(plugin.name)).run_requested_at).toBe(
      later.run_requested_at,
    );
  });

  it("answers the connector's door to its own key and not to another plugin's key or a key without connectors.manage", async () => {
    const plugin = await installed(owner);
    const other = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const { client: foreign } = await connectorKey(server, other);

    expect((await control(plugin.name, own)).plugin).toBe(plugin.name);
    refusedForScope(await foreign.getConnectorControl(plugin.name));
    refusedForScope(await stranger.getConnectorControl(plugin.name));

    for (const by of [own, stranger]) {
      for (const act of ["pause", "resume", "run"] as const) {
        refusedForScope(await by.controlConnector(plugin.name, act));
      }
    }
    expect(await control(plugin.name)).toMatchObject({
      paused: false,
      run_requested_at: null,
    });
  });

  it("answers 404 for the door of a plugin not installed and of one with no connector", async () => {
    const absent = `absent-${fresh()}`;
    const doors = (name: string, by: MarfaClient) => [
      ...(["pause", "resume", "run"] as const).map(
        (act) => [act, () => by.controlConnector(name, act)] as const,
      ),
      ["request preview", () => by.requestMappingPreview(name, {})] as const,
      ["list previews", () => by.listMappingPreviews(name)] as const,
      ["read preview", () => by.getMappingPreview(name, fresh())] as const,
    ];
    const missing = await owner.getConnectorControl(absent);
    expect(missing.status).toBe(404);
    expect(missing.error?.error.code).toBe("plugin_not_found");
    for (const [door, call] of doors(absent, owner)) {
      const answer = await call();
      expect(answer.status, door).toBe(404);
      expect(answer.error?.error.code, door).toBe("plugin_not_found");
    }
    const localAnswer = await local(server).answerMappingPreview(
      absent,
      fresh(),
      { result: {} },
    );
    expect(localAnswer.status).toBe(404);
    expect(localAnswer.error?.error.code).toBe("plugin_not_found");

    const part = fresh();
    const bare = connectorBundle({
      name: `bare-${part}`,
      source: `bare${part}`,
      issue: `bare${part}.issue`,
      comment: `bare${part}.comment`,
      ticket: "",
    });
    delete bare.connector;
    const made = await owner.installPlugin(bare);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const none = await owner.getConnectorControl(`bare-${part}`);
    expect(none.status).toBe(404);
    expect(none.error?.error.code).toBe("plugin_connector_not_found");
    for (const [door, call] of doors(`bare-${part}`, owner)) {
      const answer = await call();
      expect(answer.status, door).toBe(404);
      expect(answer.error?.error.code, door).toBe("plugin_connector_not_found");
    }
    const answered = await owner.answerMappingPreview(`bare-${part}`, fresh(), {
      result: {},
    });
    expect(answered.status).toBe(403);
    expect(answered.error?.error.code).toBe("forbidden");
    const localBare = await local(server).answerMappingPreview(
      `bare-${part}`,
      fresh(),
      { result: {} },
    );
    expect(localBare.status).toBe(404);
    expect(localBare.error?.error.code).toBe("plugin_connector_not_found");
  });

  it("clears a run request only when the connector's run report names it", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const registered = await own.registerConnector({ name: "Tracker" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);

    const asked = (await acted(plugin.name, "run")).run_requested_at as string;
    expect((await control(plugin.name, own)).run_requested_at).toBe(asked);
    const after = new Date(Date.parse(asked) + 1_000).toISOString();
    const report = (named: Record<string, unknown>) =>
      own.reportConnectorRun({
        outcome: "succeeded",
        started_at: after,
        finished_at: after,
        ...named,
      } as never);

    const unnamed = await report({});
    expect(unnamed.status, JSON.stringify(unnamed.error)).toBe(201);
    expect((await control(plugin.name)).run_requested_at).toBe(asked);

    const older = new Date(Date.parse(asked) - 1_000).toISOString();
    const stale = await report({ run_requested_at: older });
    expect(stale.status, JSON.stringify(stale.error)).toBe(201);
    expect((await control(plugin.name)).run_requested_at).toBe(asked);

    const none = await report({ run_requested_at: null });
    expect(none.status, JSON.stringify(none.error)).toBe(201);
    expect((await control(plugin.name)).run_requested_at).toBe(asked);

    const named = await report({ run_requested_at: asked });
    expect(named.status, JSON.stringify(named.error)).toBe(201);
    expect((await control(plugin.name)).run_requested_at).toBeNull();
  });

  it("keeps a run request made after the connector started the run it reports", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const registered = await own.registerConnector({ name: "Tracker" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);

    const first = (await acted(plugin.name, "run")).run_requested_at as string;
    const acting = (await control(plugin.name, own)).run_requested_at;
    expect(acting).toBe(first);
    await server.advanceClock(1_000);
    const second = (await acted(plugin.name, "run")).run_requested_at as string;
    expect(Date.parse(second)).toBeGreaterThan(Date.parse(first));

    const reported = await own.reportConnectorRun({
      outcome: "succeeded",
      started_at: first,
      finished_at: second,
      run_requested_at: acting,
    } as never);
    expect(reported.status, JSON.stringify(reported.error)).toBe(201);
    expect((await control(plugin.name)).run_requested_at).toBe(second);
  });

  it("refuses a run report whose run_requested_at is not a timestamp, and clears nothing", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const registered = await own.registerConnector({ name: "Tracker" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const asked = (await acted(plugin.name, "run")).run_requested_at as string;

    for (const wrong of ["yesterday", 17, {}]) {
      const refused = await own.reportConnectorRun({
        outcome: "succeeded",
        started_at: asked,
        finished_at: asked,
        run_requested_at: wrong,
      } as never);
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("run_requested_at");
    }
    expect((await control(plugin.name)).run_requested_at).toBe(asked);
  });

  it("takes the connector key's writes while the connector is paused", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const registered = await own.registerConnector({ name: "Tracker" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // The witness: the key writes before the pause.
    await issue(own, plugin);

    await acted(plugin.name, "pause");
    const during = await issue(own, plugin);
    const read = await own.getItem(during.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    const updated = await own.updateItem(during.id, {
      version: read.data.item.version,
      properties: { title: "edited while paused" },
    });
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const now = new Date().toISOString();
    const run = await own.reportConnectorRun({
      outcome: "succeeded",
      started_at: now,
      finished_at: now,
    } as never);
    expect(run.status, JSON.stringify(run.error)).toBe(201);
    expect((await control(plugin.name)).paused).toBe(true);
  });

  it("audits a pause, a resume and a run request", async () => {
    const plugin = await installed(owner);
    await acted(plugin.name, "run");
    await acted(plugin.name, "pause");
    await acted(plugin.name, "resume");
    for (const action of [
      "connector.run_request",
      "connector.pause",
      "connector.resume",
    ]) {
      const entries = await owner.listAudit({
        action,
        resource_id: plugin.name,
      });
      expect(entries.status, JSON.stringify(entries.error)).toBe(200);
      expect(entries.data.data, action).toHaveLength(1);
      expect(entries.data.data[0]).toMatchObject({
        action,
        resource_type: "plugin",
        resource_id: plugin.name,
      });
    }
  });

  it("lists every source a connector holds in code-point order: another connector's, a claimed one, and one a state document, an agreement, a purged link or an inbound endpoint keeps", async () => {
    const registered = async (plugin: ConnectorPlugin) => {
      const { client } = await connectorKey(server, plugin);
      const made = await client.registerConnector({ name: "Tracker" });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const process = randomUUID();
      const hold = await client.takeConnectorHold(made.data.id, process);
      expect(hold.status, JSON.stringify(hold.error)).toBe(200);
      return { client, id: made.data.id as string, process };
    };
    const removed = async (plugin: ConnectorPlugin) => {
      const answer = await owner.removePlugin(plugin.name);
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    };

    const reading = await installed(owner);
    const { client: readingKey, id: readingKeyId } = await connectorKey(
      server,
      reading,
    );
    const other = await installed(owner);
    await connectorKey(server, other);
    const claimed = `claimed-${fresh()}`;
    const claim = await local(server).updateKey(readingKeyId, {
      sources: [claimed],
    });
    expect(claim.status, JSON.stringify(claim.error)).toBe(200);

    const stated = await installed(owner);
    const stating = await registered(stated);
    const state = await stating.client.replaceConnectorState(stating.id, {
      process: stating.process,
      state: { cursor: "kept" },
    });
    expect(state.status, JSON.stringify(state.error)).toBe(200);
    await removed(stated);

    const agreed = await installed(owner);
    const agreeing = await registered(agreed);
    const agreement = await agreeing.client.writeConnectorAgreements(
      agreeing.id,
      {
        process: agreeing.process,
        set: [
          {
            item_id: (await issue(agreeing.client, agreed)).id as string,
            waiting: false,
            record: {},
          },
        ],
      },
    );
    expect(agreement.status, JSON.stringify(agreement.error)).toBe(200);
    await removed(agreed);

    const linked = await installed(owner);
    const linking = await registered(linked);
    const purging = (await issue(linking.client, linked)).id as string;
    const link = await linking.client.writeConnectorAgreements(linking.id, {
      process: linking.process,
      set: [{ item_id: purging, waiting: false, record: {}, link: "record-1" }],
    });
    expect(link.data?.written, JSON.stringify(link.error)).toBe(1);
    expect((await owner.deleteItem(purging)).status).toBe(200);
    const purged = await owner.purgeItem(purging);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);
    await removed(linked);

    const hooked = await installed(owner);
    const hooking = await registered(hooked);
    const endpoint = await hooking.client.createInboundEndpoint(hooking.id);
    expect(endpoint.status, JSON.stringify(endpoint.error)).toBe(201);

    // The witness: a plugin removed with nothing kept leaves its source unheld.
    const bare = await installed(owner);
    await registered(bare);
    expect((await control(reading.name)).held_sources).toContain(bare.source);
    await removed(bare);

    const held = (await control(reading.name)).held_sources as string[];
    expect(held).toEqual(
      expect.arrayContaining([
        reading.source,
        other.source,
        claimed,
        stated.source,
        agreed.source,
        linked.source,
        hooked.source,
      ]),
    );
    expect(held).not.toContain(bare.source);
    expect(held).toEqual(
      [...held].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)),
    );
    expect((await control(reading.name, readingKey)).held_sources).toEqual(
      held,
    );
  });

  it("removes the pause, the run request and the previews with the plugin", async () => {
    const plugin = await installed(owner);
    await acted(plugin.name, "run");
    const preview = await previewed(plugin.name, { kind: "issue" });
    // The witness: the state stands before the plugin goes.
    expect(await control(plugin.name)).toMatchObject({ previews: 1 });
    expect((await control(plugin.name)).run_requested_at).not.toBeNull();

    const removed = await owner.removePlugin(plugin.name);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    const again = await owner.installPlugin(connectorBundle(plugin));
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect(await control(plugin.name)).toMatchObject({
      paused: false,
      run_requested_at: null,
      previews: 0,
    });
    const gone = await owner.getMappingPreview(plugin.name, preview.id);
    expect(gone.status).toBe(404);
    expect(gone.error?.error.code).toBe("connector_preview_not_found");

    await acted(plugin.name, "pause");
    expect((await owner.removePlugin(plugin.name)).status).toBe(200);
    expect((await owner.installPlugin(connectorBundle(plugin))).status).toBe(
      201,
    );
    expect((await control(plugin.name)).paused).toBe(false);
  });
});

async function interval(name: string, every: unknown) {
  return owner.setConnectorInterval(name, { every_minutes: every });
}

async function newerVersion(
  plugin: ConnectorPlugin,
  every?: unknown,
  version = "1.1.0",
) {
  const bundle = connectorBundle(plugin);
  bundle.version = version;
  (bundle.connector as Record<string, unknown>).runs =
    every === undefined ? { on: "host" } : { on: "host", every_minutes: every };
  return owner.installPlugin(bundle);
}

function errorPaths(answer: { error?: any }): string[] {
  return (answer.error?.error.details?.errors ?? []).map(
    (fault: { path: string }) => fault.path,
  );
}

describe("how often a connector runs", () => {
  it("answers the interval in force, the plugin's default and the owner's choice, and gives the host the interval in force", async () => {
    const plain = await installed(owner);
    const declared = await installed(owner, (bundle) => {
      bundle.connector.runs.every_minutes = 60;
    });
    const { host } = await connectorKey(server, plain);
    const { host: declaredHost } = await connectorKey(server, declared);

    expect(await control(plain.name)).toMatchObject({
      run_every_minutes: 15,
      run_every_minutes_default: 15,
      run_every_minutes_set: null,
    });
    expect(await control(declared.name)).toMatchObject({
      run_every_minutes: 60,
      run_every_minutes_default: 60,
      run_every_minutes_set: null,
    });
    expect(await hosted(host, plain.name)).toMatchObject({
      run_every_minutes: 15,
    });
    expect(await hosted(declaredHost, declared.name)).toMatchObject({
      run_every_minutes: 60,
    });

    const set = await interval(declared.name, 5);
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    await expectMatchesSchema(
      "PUT",
      "/plugins/{name}/connector/interval",
      200,
      set.data,
    );
    expect(set.data).toMatchObject({
      run_every_minutes: 5,
      run_every_minutes_default: 60,
      run_every_minutes_set: 5,
    });
    expect(await control(declared.name)).toEqual(set.data);
    expect(await hosted(declaredHost, declared.name)).toMatchObject({
      run_every_minutes: 5,
    });

    const top = await interval(plain.name, 1440);
    expect(top.status, JSON.stringify(top.error)).toBe(200);
    expect(top.data).toMatchObject({
      run_every_minutes: 1440,
      run_every_minutes_default: 15,
      run_every_minutes_set: 1440,
    });

    const cleared = await owner.clearConnectorInterval(declared.name);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    await expectMatchesSchema(
      "DELETE",
      "/plugins/{name}/connector/interval",
      200,
      cleared.data,
    );
    expect(cleared.data).toMatchObject({
      run_every_minutes: 60,
      run_every_minutes_default: 60,
      run_every_minutes_set: null,
    });
    expect(await hosted(declaredHost, declared.name)).toMatchObject({
      run_every_minutes: 60,
    });
    const again = await owner.clearConnectorInterval(declared.name);
    expect(again.status, JSON.stringify(again.error)).toBe(200);
    expect(again.data).toEqual(cleared.data);
  });

  it("answers the same value set again as it stood, and records nothing for it", async () => {
    const plugin = await installed(owner);
    const first = await interval(plugin.name, 30);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    await server.advanceClock(1_000);
    const second = await interval(plugin.name, 30);
    expect(second.status, JSON.stringify(second.error)).toBe(200);
    expect(second.data).toEqual(first.data);
    const entries = await owner.listAudit({
      action: "connector.interval",
      resource_id: plugin.name,
    });
    expect(entries.status, JSON.stringify(entries.error)).toBe(200);
    expect(entries.data.data).toHaveLength(1);
    // The witness: another value is recorded.
    expect((await interval(plugin.name, 31)).status).toBe(200);
    const after = await owner.listAudit({
      action: "connector.interval",
      resource_id: plugin.name,
    });
    expect(after.data.data).toHaveLength(2);
  });

  it("refuses 400 validation_error an interval that is not a whole number from 5 to 1440, a null, another member or no body, naming each path and storing nothing", async () => {
    const plugin = await installed(owner);
    // The witness: both bounds are taken.
    for (const edge of [5, 1440]) {
      expect((await interval(plugin.name, edge)).status, `${edge}`).toBe(200);
    }
    for (const odd of ["30", 30.5, 4, 1441, 0, -15, null, true, [], {}]) {
      const refused = await interval(plugin.name, odd);
      expect(refused.status, JSON.stringify(odd)).toBe(400);
      expect(refused.error?.error.code, JSON.stringify(odd)).toBe(
        "validation_error",
      );
      expect(errorPaths(refused), JSON.stringify(odd)).toEqual([
        "/every_minutes",
      ]);
    }
    const empty = await owner.setConnectorInterval(plugin.name, {});
    expect(empty.status).toBe(400);
    expect(empty.error?.error.code).toBe("validation_error");
    expect(errorPaths(empty)).toEqual(["/every_minutes"]);

    const extra = await owner.setConnectorInterval(plugin.name, {
      every_minutes: 20,
      note: "x",
    });
    expect(extra.status).toBe(400);
    expect(extra.error?.error.code).toBe("validation_error");
    expect(errorPaths(extra)).toEqual(["/note"]);

    const none = await owner.setConnectorInterval(plugin.name);
    expect(none.status).toBe(400);
    expect(none.error?.error.code).toBe("validation_error");
    expect((await control(plugin.name)).run_every_minutes_set).toBe(1440);
  });

  it("answers the interval doors 403 to a key without connectors.manage and to the connector's own key, and 404 for a plugin not installed or with no connector", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    for (const by of [own, stranger]) {
      refusedForScope(
        await by.setConnectorInterval(plugin.name, { every_minutes: 20 }),
      );
      refusedForScope(await by.clearConnectorInterval(plugin.name));
    }
    expect((await control(plugin.name)).run_every_minutes_set).toBeNull();

    const missing = `absent-${fresh()}`;
    for (const answer of [
      await interval(missing, 20),
      await owner.clearConnectorInterval(missing),
    ]) {
      expect(answer.status).toBe(404);
      expect(answer.error?.error.code).toBe("plugin_not_found");
    }
    const part = fresh();
    const bare = connectorBundle({
      name: `bare-${part}`,
      source: `bare${part}`,
      issue: `bare${part}.issue`,
      comment: `bare${part}.comment`,
      ticket: "",
    });
    delete bare.connector;
    expect((await owner.installPlugin(bare)).status).toBe(201);
    for (const answer of [
      await interval(`bare-${part}`, 20),
      await owner.clearConnectorInterval(`bare-${part}`),
    ]) {
      expect(answer.status).toBe(404);
      expect(answer.error?.error.code).toBe("plugin_connector_not_found");
    }
  });

  it("audits setting and clearing an interval", async () => {
    const plugin = await installed(owner);
    await interval(plugin.name, 45);
    await owner.clearConnectorInterval(plugin.name);
    for (const action of ["connector.interval", "connector.interval_clear"]) {
      const entries = await owner.listAudit({
        action,
        resource_id: plugin.name,
      });
      expect(entries.status, JSON.stringify(entries.error)).toBe(200);
      expect(entries.data.data, action).toHaveLength(1);
      expect(entries.data.data[0]).toMatchObject({
        action,
        resource_type: "plugin",
        resource_id: plugin.name,
      });
    }
  });

  it("keeps the owner's interval through a newer version, follows a newer default where none is chosen, and drops the choice with the plugin", async () => {
    const chosen = await installed(owner);
    const unchosen = await installed(owner);
    await interval(chosen.name, 90);

    for (const plugin of [chosen, unchosen]) {
      const updated = await newerVersion(plugin, 120);
      expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    }
    expect(await control(chosen.name)).toMatchObject({
      run_every_minutes: 90,
      run_every_minutes_default: 120,
      run_every_minutes_set: 90,
    });
    expect(await control(unchosen.name)).toMatchObject({
      run_every_minutes: 120,
      run_every_minutes_default: 120,
      run_every_minutes_set: null,
    });

    const refused = await newerVersion(unchosen, 4, "1.2.0");
    expect(refused.status, JSON.stringify(refused.error)).toBe(400);
    expect(errorPaths(refused)).toContain("/connector/runs/every_minutes");
    expect((await control(unchosen.name)).run_every_minutes).toBe(120);

    const dropped = await newerVersion(unchosen, undefined, "1.2.0");
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    expect((await control(unchosen.name)).run_every_minutes).toBe(15);

    expect((await owner.removePlugin(chosen.name)).status).toBe(200);
    expect((await owner.installPlugin(connectorBundle(chosen))).status).toBe(
      201,
    );
    expect(await control(chosen.name)).toMatchObject({
      run_every_minutes: 15,
      run_every_minutes_set: null,
    });
  });
});

describe("mapping previews", () => {
  it("stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given", async () => {
    const plugin = await installed(owner);
    const other = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const { client: foreign } = await connectorKey(server, other);
    const item = await issue(own, plugin);

    const made = await owner.requestMappingPreview(plugin.name, {
      kind: "issue",
      item_id: item.id,
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/previews",
      201,
      made.data,
    );
    expect(made.data).toMatchObject({
      kind: "issue",
      item_id: item.id,
      mapping: null,
      status: "pending",
      result: null,
      error: null,
      answered_at: null,
    });
    expect(
      Date.parse(made.data.expires_at) - Date.parse(made.data.created_at),
    ).toBe(TEN_MINUTES_MS);

    const draft = await previewed(plugin.name, {
      kind: "issue",
      mapping: {
        target_type: plugin.ticket,
        fields: { title: { from: "title" }, reporter: { fixed: "tracker" } },
      },
    });
    expect(draft.mapping).toEqual({
      enabled: true,
      target_type: plugin.ticket,
      tier: "feed",
      status_overrides: {},
      fields: { title: { from: "title" }, reporter: { fixed: "tracker" } },
    });

    refusedForScope(
      await stranger.requestMappingPreview(plugin.name, { kind: "issue" }),
    );
    refusedForScope(
      await own.requestMappingPreview(plugin.name, { kind: "issue" }),
    );
    expect((await control(plugin.name)).previews).toBe(2);

    const listed = await own.listMappingPreviews(plugin.name, "pending");
    expect(listed.status, JSON.stringify(listed.error)).toBe(200);
    await expectMatchesSchema(
      "GET",
      "/plugins/{name}/connector/previews",
      200,
      listed.data,
    );
    expect(listed.data.data.map((preview) => preview.id)).toEqual([
      made.data.id,
      draft.id,
    ]);
    expect(listed.data.next_cursor).toBeNull();
    expect(
      (await owner.listMappingPreviews(plugin.name)).data.data,
    ).toHaveLength(2);
    refusedForScope(await foreign.listMappingPreviews(plugin.name));
    refusedForScope(await stranger.listMappingPreviews(plugin.name));
    const badStatus = await own.listMappingPreviews(plugin.name, "done");
    expect(badStatus.status).toBe(400);
    expect(badStatus.error?.error.code).toBe("validation_error");

    const result = {
      type: plugin.issue,
      title: "Hello",
      properties: {
        title: "Hello",
        opened_by: "someone",
        nested: [1, { a: null }],
      },
      source_item: item.id,
    };
    const ready = await own.answerMappingPreview(plugin.name, made.data.id, {
      result,
    });
    expect(ready.status, JSON.stringify(ready.error)).toBe(200);
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/previews/{id}",
      200,
      ready.data,
    );
    expect(ready.data).toMatchObject({ status: "ready", result, error: null });
    expect(typeof ready.data.answered_at).toBe("string");

    const failed = await own.answerMappingPreview(plugin.name, draft.id, {
      error: "The template stopped at line 2.",
    });
    expect(failed.status, JSON.stringify(failed.error)).toBe(200);
    expect(failed.data).toMatchObject({
      status: "failed",
      result: null,
      error: "The template stopped at line 2.",
    });

    const read = await owner.getMappingPreview(plugin.name, made.data.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema(
      "GET",
      "/plugins/{name}/connector/previews/{id}",
      200,
      read.data,
    );
    expect(read.data).toEqual(ready.data);
    expect((await own.getMappingPreview(plugin.name, draft.id)).data).toEqual(
      failed.data,
    );
    refusedForScope(await stranger.getMappingPreview(plugin.name, draft.id));

    const twice = await own.answerMappingPreview(plugin.name, made.data.id, {
      result: { type: plugin.issue, properties: { title: "Again" } },
    });
    expect(twice.status).toBe(409);
    expect(twice.error?.error.code).toBe("connector_preview_answered");
    expect(
      (await owner.getMappingPreview(plugin.name, made.data.id)).data.result,
    ).toEqual(result);

    expect(
      (await own.listMappingPreviews(plugin.name, "pending")).data.data,
    ).toEqual([]);
    expect(
      (await own.listMappingPreviews(plugin.name, "ready")).data.data.map(
        (preview) => preview.id,
      ),
    ).toEqual([made.data.id]);
    expect((await own.listMappingPreviews(plugin.name)).data.data).toHaveLength(
      2,
    );
    expect((await control(plugin.name)).previews).toBe(0);
  });

  it("stores a draft naming another target type without fields or status overrides as a save would store it", async () => {
    const plugin = await installed(owner, (bundle) => {
      bundle.connector.kinds[0].default_mapping = {
        status_overrides: { in_progress: "completed" },
      };
    });
    const target = `user.bug${fresh()}`;
    const registered = await owner.registerType({
      id: target,
      parent: "core.task",
      fields: { number: { type: "integer" }, triage: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // The witness: the kind's own default holds a field and an override the target would not take.
    const before = (await owner.getConnectorMapping(plugin.name)).data;
    expect(before.kinds.issue.fields.opened_by).toEqual({ from: "opened_by" });
    expect(before.kinds.issue.status_overrides).toEqual({
      in_progress: "completed",
    });

    const draft = await previewed(plugin.name, {
      kind: "issue",
      mapping: { target_type: target },
    });
    expect(draft.mapping?.target_type).toBe(target);
    expect(draft.mapping?.status_overrides).toEqual({});
    expect(draft.mapping?.fields.number).toEqual({ from: "number" });
    expect(Object.keys(draft.mapping?.fields ?? {})).not.toContain("opened_by");
    expect(
      (await owner.getMappingPreview(plugin.name, draft.id)).data.mapping,
    ).toEqual(draft.mapping);

    const save = await owner.saveConnectorMapping(plugin.name, {
      version: 0,
      kinds: { issue: { target_type: target } },
    });
    expect(save.status, JSON.stringify(save.error)).toBe(200);
    expect(draft.mapping).toEqual(save.data.kinds.issue);
  });

  it("refuses a preview of an unknown kind, of an item outside the connector's source, and of a draft a save would refuse, naming each path", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);

    const unknown = await owner.requestMappingPreview(plugin.name, {
      kind: "nope",
    });
    expect(unknown.status).toBe(400);
    expect(paths(unknown.error)).toEqual(["/kind"]);
    expect(
      paths((await owner.requestMappingPreview(plugin.name, {})).error),
    ).toEqual(["/kind"]);
    const shape = await owner.requestMappingPreview(plugin.name, {
      kind: "issue",
      item_id: 5,
      mapping: "all",
      extra: true,
    });
    expect(shape.status).toBe(400);
    expect(shape.error?.error.code).toBe("validation_error");
    expect(paths(shape.error).sort()).toEqual([
      "/extra",
      "/item_id",
      "/mapping",
    ]);

    const owned = await owner.createItem({
      type: "core.note",
      properties: { title: "the owner's note" },
    });
    expect(owned.status, JSON.stringify(owned.error)).toBe(201);
    for (const itemId of [owned.data.item.id, randomUUID()]) {
      const outside = await owner.requestMappingPreview(plugin.name, {
        kind: "issue",
        item_id: itemId,
      });
      expect(outside.status).toBe(400);
      expect(outside.error?.error.code).toBe("validation_error");
      expect(paths(outside.error)).toEqual(["/item_id"]);
    }

    const unfilled = await owner.requestMappingPreview(plugin.name, {
      kind: "issue",
      mapping: {
        target_type: plugin.ticket,
        fields: { title: { from: "title" } },
      },
    });
    expect(unfilled.status).toBe(400);
    expect(paths(unfilled.error)).toEqual(["/mapping/fields/reporter"]);
    const tier = await owner.requestMappingPreview(plugin.name, {
      kind: "issue",
      mapping: { tier: "archive" },
    });
    expect(tier.status).toBe(400);
    expect(paths(tier.error)).toEqual(["/mapping/tier"]);
    expect((await control(plugin.name)).previews).toBe(0);

    // The witness: an item the connector brought, and a draft a save takes, are taken.
    const item = await issue(own, plugin);
    await previewed(plugin.name, {
      kind: "issue",
      item_id: item.id,
      mapping: { tier: "library" },
    });
    expect((await control(plugin.name)).previews).toBe(1);
  });

  it("refuses a new preview 409 connector_previews_full while twenty pending previews are live, and stores nothing", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const made: string[] = [];
    for (let at = 0; at < 20; at += 1) {
      made.push((await previewed(plugin.name, { kind: "comment" })).id);
    }
    const full = await owner.requestMappingPreview(plugin.name, {
      kind: "comment",
    });
    expect(full.status).toBe(409);
    expect(full.error?.error.code).toBe("connector_previews_full");
    expect(full.error?.error.details?.limit).toBe(20);
    expect(
      (await own.listMappingPreviews(plugin.name)).data.data.map(
        (held) => held.id,
      ),
    ).toEqual(made);
  });

  it("removes the oldest answered preview to make a new one once twenty are live, and lists no more than twenty", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const made: string[] = [];
    for (let at = 0; at < 20; at += 1) {
      made.push((await previewed(plugin.name, { kind: "comment" })).id);
    }
    const ready = await own.answerMappingPreview(plugin.name, made[5]!, {
      result: { type: plugin.comment, properties: { title: "rendered" } },
    });
    expect(ready.status, JSON.stringify(ready.error)).toBe(200);
    const failed = await own.answerMappingPreview(plugin.name, made[10]!, {
      error: "No comment to render.",
    });
    expect(failed.status, JSON.stringify(failed.error)).toBe(200);

    const one = (await previewed(plugin.name, { kind: "comment" })).id;
    const gone = await owner.getMappingPreview(plugin.name, made[5]!);
    expect(gone.status).toBe(404);
    expect(gone.error?.error.code).toBe("connector_preview_not_found");
    expect((await owner.getMappingPreview(plugin.name, made[10]!)).status).toBe(
      200,
    );
    let listed = (await own.listMappingPreviews(plugin.name)).data.data;
    expect(listed.map((held) => held.id)).toEqual([
      ...made.filter((_, at) => at !== 5),
      one,
    ]);

    const two = (await previewed(plugin.name, { kind: "comment" })).id;
    listed = (await own.listMappingPreviews(plugin.name)).data.data;
    expect(listed.map((held) => held.id)).toEqual([
      ...made.filter((_, at) => at !== 5 && at !== 10),
      one,
      two,
    ]);
    expect((await control(plugin.name)).previews).toBe(20);

    const full = await owner.requestMappingPreview(plugin.name, {
      kind: "comment",
    });
    expect(full.status).toBe(409);
    expect(full.error?.error.code).toBe("connector_previews_full");
    expect((await own.listMappingPreviews(plugin.name)).data.data).toHaveLength(
      20,
    );
  });

  it("refuses an answer of the wrong shape, an oversized result and an answer from another key, and changes nothing", async () => {
    const plugin = await installed(owner);
    const other = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const { client: foreign } = await connectorKey(server, other);
    const preview = await previewed(plugin.name, { kind: "issue" });
    const rendered = (properties: Record<string, unknown>) => ({
      type: plugin.issue,
      properties,
    });

    for (const [body, named] of [
      [{}, null],
      [{ result: {}, error: "both" }, null],
      [{ result: [1] }, ["/result"]],
      [{ error: "" }, ["/error"]],
      [{ error: "x".repeat(501) }, ["/error"]],
      [{ result: rendered({}), extra: 1 }, ["/extra"]],
      [{ result: rendered({ text: "a".repeat(70_000) }) }, ["/result"]],
    ] as const) {
      const refused = await own.answerMappingPreview(
        plugin.name,
        preview.id,
        body,
      );
      expect(refused.status, JSON.stringify(body).slice(0, 80)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      if (named !== null) expect(paths(refused.error)).toEqual(named);
    }

    for (const by of [foreign, owner, stranger]) {
      const refused = await by.answerMappingPreview(plugin.name, preview.id, {
        result: rendered({ title: "not yours" }),
      });
      expect(refused.status).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
    }
    expect(
      (await owner.getMappingPreview(plugin.name, preview.id)).data.status,
    ).toBe("pending");

    // The witness: a result under the bound is kept as given.
    const large = rendered({ text: "a".repeat(60_000) });
    const kept = await own.answerMappingPreview(plugin.name, preview.id, {
      result: large,
    });
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    expect(kept.data.result).toEqual(large);
  });

  it("refuses a result that is not an item of the kind's target type, naming each path, and keeps one that is", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const item = await issue(own, plugin);
    const preview = await previewed(plugin.name, {
      kind: "issue",
      item_id: item.id,
    });
    const drafted = await previewed(plugin.name, {
      kind: "issue",
      mapping: {
        target_type: plugin.ticket,
        fields: { title: { from: "title" }, reporter: { fixed: "tracker" } },
      },
    });
    const fields = { title: "Rendered" };

    for (const [result, named] of [
      [{ properties: fields }, ["/result/type"]],
      [{ type: plugin.ticket, properties: fields }, ["/result/type"]],
      [{ type: plugin.issue }, ["/result/properties"]],
      [{ type: plugin.issue, properties: [1] }, ["/result/properties"]],
      [{ type: plugin.issue, properties: fields, title: 3 }, ["/result/title"]],
      [
        { type: plugin.issue, properties: fields, source_item: 7 },
        ["/result/source_item"],
      ],
      [{ type: plugin.issue, properties: fields, fields }, ["/result/fields"]],
      [
        { type: plugin.issue, properties: fields, tags: "later" },
        ["/result/tags"],
      ],
      [{ type: plugin.issue, properties: fields, tags: [1] }, ["/result/tags"]],
      [{ title: "Rendered" }, ["/result/type", "/result/properties"]],
    ] as const) {
      const refused = await own.answerMappingPreview(plugin.name, preview.id, {
        result,
      });
      expect(refused.status, JSON.stringify(result)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(paths(refused.error).sort()).toEqual([...named].sort());
    }
    const wrongForDraft = await own.answerMappingPreview(
      plugin.name,
      drafted.id,
      { result: { type: plugin.issue, properties: fields } },
    );
    expect(wrongForDraft.status).toBe(400);
    expect(paths(wrongForDraft.error)).toEqual(["/result/type"]);
    expect(
      (await owner.getMappingPreview(plugin.name, preview.id)).data.status,
    ).toBe("pending");

    // The witness: each preview takes a result of its own target type.
    const whole = {
      type: plugin.issue,
      properties: fields,
      title: "Rendered",
      tags: ["reading", "later"],
      source_item: item.id,
    };
    const kept = await own.answerMappingPreview(plugin.name, preview.id, {
      result: whole,
    });
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    expect(kept.data.result).toEqual(whole);
    const fromService = {
      type: plugin.ticket,
      properties: { title: "Rendered", reporter: "tracker" },
      source_item: null,
    };
    const keptDraft = await own.answerMappingPreview(plugin.name, drafted.id, {
      result: fromService,
    });
    expect(keptDraft.status, JSON.stringify(keptDraft.error)).toBe(200);
    await expectMatchesSchema(
      "POST",
      "/plugins/{name}/connector/previews/{id}",
      200,
      keptDraft.data,
    );
    expect(keptDraft.data.result).toEqual(fromService);
  });

  it(
    "answers 404 connector_preview_not_found for a preview once 10 minutes have passed, and lists it no longer",
    // The test moves the server's clock, which a second run cannot move back.
    { retry: 0 },
    async () => {
      const plugin = await installed(owner);
      const { client: own } = await connectorKey(server, plugin);
      const preview = await previewed(plugin.name, { kind: "issue" });
      const unknown = await owner.getMappingPreview(plugin.name, randomUUID());
      expect(unknown.status).toBe(404);
      expect(unknown.error?.error.code).toBe("connector_preview_not_found");

      await server.advanceClock(TEN_MINUTES_MS - 2_000);
      // The witness: just before its end the preview is read and listed.
      expect(
        (await owner.getMappingPreview(plugin.name, preview.id)).status,
      ).toBe(200);
      expect(
        (await own.listMappingPreviews(plugin.name)).data.data.map(
          (held) => held.id,
        ),
      ).toEqual([preview.id]);

      await server.advanceClock(3_000);
      const gone = await owner.getMappingPreview(plugin.name, preview.id);
      expect(gone.status).toBe(404);
      expect(gone.error?.error.code).toBe("connector_preview_not_found");
      const late = await own.answerMappingPreview(plugin.name, preview.id, {
        result: { type: plugin.issue, properties: { title: "too late" } },
      });
      expect(late.status).toBe(404);
      expect(late.error?.error.code).toBe("connector_preview_not_found");
      expect((await own.listMappingPreviews(plugin.name)).data.data).toEqual(
        [],
      );
      expect((await control(plugin.name)).previews).toBe(0);
    },
  );
});

describe("an archive", () => {
  it("carries no pause, run request or preview in an archive, and a restore leaves the connector running with none", async () => {
    const plugin = await installed(owner);
    await acted(plugin.name, "run");
    await interval(plugin.name, 45);
    const preview = await previewed(plugin.name, { kind: "issue" });
    const asked = await owner.exportArchive({ state: "any" });
    expect(asked.status).toBe(200);
    await acted(plugin.name, "pause");
    const paused = await owner.exportArchive({ state: "any" });
    expect(paused.status).toBe(200);

    for (const archive of [asked.data, paused.data]) {
      const lines = archiveLines(archive, "instance");
      // The witness: the archive carries the plugin whose state it leaves out.
      expect(
        lines.some(
          (line) =>
            "plugin" in line &&
            (line.plugin as { name?: string } | undefined)?.name ===
              plugin.name,
        ),
      ).toBe(true);
      const text = JSON.stringify(lines);
      expect(text).not.toContain("run_requested_at");
      expect(text).not.toContain('"paused"');
      expect(text).not.toContain("run_every_minutes");
      expect(text).not.toContain(preview.id);
    }

    const restored = await local(destination).restoreArchive(paused.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(await control(plugin.name, local(destination))).toMatchObject({
      paused: false,
      run_requested_at: null,
      run_every_minutes: 15,
      run_every_minutes_set: null,
      previews: 0,
    });
  });
});
