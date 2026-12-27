import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ConnectorRow } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DAY_MS, runJob, writerOf } from "../../utils/moved-clock.js";
import { linkedHost } from "../../utils/plugin-connector.js";
import {
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";

// A server of its own: one test moves its clock past a key's retention.
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-successor");
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function registrationsOf(source: string): Promise<ConnectorRow[]> {
  const listed = await owner.listConnectors();
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.filter((row) => row.source === source);
}

async function run(
  by: MarfaClient,
  id: string,
  summary: string,
): Promise<void> {
  const reported = await by.reportConnectorRun(
    {
      outcome: "succeeded",
      started_at: "2026-01-01T00:00:00.000Z",
      finished_at: "2026-01-01T00:00:01.000Z",
      summary,
    },
    id,
  );
  expect(reported.status, JSON.stringify(reported.error)).toBe(201);
}

async function runsOf(id: string): Promise<(string | null | undefined)[]> {
  const listed = await owner.listConnectorRuns(id);
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((one) => one.summary);
}

async function busy(label: string): Promise<RegisteredConnector> {
  const held = await connectorOn(server, label, {
    register: { name: label, description: "The first version" },
  });
  await run(held.client, held.id, "first");
  expect((await held.client.sendConnectorHeartbeat(held.id)).status).toBe(200);
  expect(
    (await held.client.takeConnectorHold(held.id, "first process")).status,
  ).toBe(200);
  return held;
}

it("moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold", async () => {
  const held = await busy("Moved");
  const [before] = await registrationsOf(held.source);
  expect(before).toMatchObject({
    id: held.id,
    key_id: held.keyId,
    last_heartbeat_at: expect.any(String),
    hold_expires_at: expect.any(String),
    last_run: { summary: "first" },
  });

  const next = await held.remint();
  // Until the next key registers, the registration stands under the revoked one.
  expect(await registrationsOf(held.source)).toEqual([before]);

  const taken = await next.client.registerConnector({
    name: "Moved on",
    read_only_types: [held.type],
  });
  expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  expect(taken.data).toEqual({
    ...before,
    key_id: next.keyId,
    name: "Moved on",
    description: null,
    read_only_types: [held.type],
    updated_at: taken.data.updated_at,
    hold_expires_at: null,
  });
  expect(Date.parse(taken.data.updated_at)).toBeGreaterThanOrEqual(
    Date.parse(before!.updated_at),
  );
  expect(await registrationsOf(held.source)).toEqual([taken.data]);

  await run(next.client, held.id, "second");
  expect(await runsOf(held.id)).toEqual(["second", "first"]);
  const audited = await owner.listAudit({
    action: "connector.register",
    resource_id: held.id,
  });
  expect(
    audited.data.data.map((entry) => [entry.key_id, entry.details]),
  ).toEqual([
    [next.keyId, { name: "Moved on", created: false }],
    [held.keyId, { name: "Moved", created: true }],
  ]);
});

it("answers 200 twice with the source's registration when its next key registers twice at once", async () => {
  const held = await busy("Twice");
  const next = await held.remint();
  const answers = await Promise.all([
    next.client.registerConnector({ name: "Twice" }),
    next.client.registerConnector({ name: "Twice" }),
  ]);
  expect(answers.map((answer) => [answer.status, answer.data.id])).toEqual([
    [200, held.id],
    [200, held.id],
  ]);
  expect(await registrationsOf(held.source)).toHaveLength(1);
});

it("refuses the ended key every write to the registration its successor took over, and leaves what the successor has", async () => {
  const held = await busy("Ended");
  const next = await held.remint();
  const taken = await next.client.registerConnector({ name: "Ended" });
  expect(taken.status).toBe(200);
  expect(
    (await next.client.takeConnectorHold(held.id, "next process")).status,
  ).toBe(200);
  const put = await next.client.replaceConnectorState(held.id, {
    process: "next process",
    state: { cursor: 2 },
  });
  expect(put.status, JSON.stringify(put.error)).toBe(200);
  const [before] = await registrationsOf(held.source);

  const old = held.client;
  for (const refused of [
    await old.registerConnector({ name: "Late" }),
    await old.sendConnectorHeartbeat(held.id),
    await old.reportConnectorRun(
      {
        outcome: "failed",
        started_at: "2026-01-01T00:00:00.000Z",
        finished_at: "2026-01-01T00:00:01.000Z",
      },
      held.id,
    ),
    await old.takeConnectorHold(held.id, "first process"),
    await old.releaseConnectorHold(held.id, "next process"),
    await old.replaceConnectorState(held.id, {
      process: "next process",
      state: { cursor: 1 },
    }),
    await old.writeConnectorAgreements(held.id, {
      process: "next process",
      set: [],
    }),
    await old.deleteConnector(held.id),
  ]) {
    expect(refused.status).toBe(401);
  }
  expect(await registrationsOf(held.source)).toEqual([before]);
  expect((await next.client.getConnectorState(held.id)).data.state).toEqual({
    cursor: 2,
  });
});

it("reads items read only by the types the next key declares, and by none the ended key did", async () => {
  const held = await connectorOn(server, "Declared", { register: false });
  await held.register({ name: "Declared", read_only_types: [held.type] });
  const made = await held.client.createItem({
    type: held.type,
    properties: { note: "declared" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const reader = writerOf(server);
  const readOnly = async () => {
    const read = await reader.getItem(made.data.item.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    return read.data.item.read_only;
  };
  expect(await readOnly()).toBe(true);

  const plain = await held.remint();
  expect(
    (await plain.client.registerConnector({ name: "Declared" })).status,
  ).toBe(200);
  expect(await readOnly()).toBe(false);

  const again = await held.remint();
  expect(
    (
      await again.client.registerConnector({
        name: "Declared",
        read_only_types: [held.type],
      })
    ).status,
  ).toBe(200);
  expect(await readOnly()).toBe(true);
});

it("keeps one registration as its connector moves to another host and its host is removed, and starts another once the plugin is installed again", async () => {
  const held = await busy("Hosts");
  const other = await linkedHost(server, `successor ${randomUUID()}`);
  const keyFrom = async (client: MarfaClient) => {
    const minted = await client.mintConnectorKey(held.plugin);
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    return new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key as string,
    });
  };

  expect((await owner.assignConnector(held.plugin, null)).status).toBe(200);
  expect((await registrationsOf(held.source)).map((row) => row.id)).toEqual([
    held.id,
  ]);
  expect((await owner.assignConnector(held.plugin, other.id)).status).toBe(200);
  const moved = await keyFrom(other.client);
  const taken = await moved.registerConnector({ name: "Hosts" });
  expect([taken.status, taken.data.id]).toEqual([200, held.id]);
  expect((await owner.removeConnectorHost(other.id)).status).toBe(200);
  expect(await runsOf(held.id)).toEqual(["first"]);

  // The key's row goes after its retention, and the registration is the plugin's all the same.
  await server.advanceClock(31 * DAY_MS);
  await runJob(server, "credential-cleanup", AbortSignal.timeout(30_000));
  expect(await registrationsOf(held.source)).toHaveLength(1);
  const removed = await owner.removePlugin(held.plugin);
  expect(removed.status, JSON.stringify(removed.error)).toBe(200);
  expect(removed.data).toMatchObject({
    removed: {
      connector: {
        source: held.source,
        key_id: null,
        registrations: [held.id],
      },
    },
  });
  expect(await registrationsOf(held.source)).toEqual([]);

  const installed = await owner.installPlugin(held.bundle);
  expect(installed.status, JSON.stringify(installed.error)).toBe(201);
  const last = await linkedHost(server, `successor ${randomUUID()}`);
  expect((await owner.assignConnector(held.plugin, last.id)).status).toBe(200);
  const fresh = await (
    await keyFrom(last.client)
  ).registerConnector({ name: "Hosts" });
  expect(fresh.status, JSON.stringify(fresh.error)).toBe(201);
  expect(fresh.data.id).not.toBe(held.id);
  expect(await runsOf(fresh.data.id)).toEqual([]);
});
