import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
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

const off = {
  mode: "off",
  warning:
    "At its last reported start, this connector ran without the operating-system sandbox. The host's usual limits still applied.",
};
const on = { mode: "on", warning: null };
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-sandbox");
  owner = (
    await ownerKey(server, [
      "schema.write",
      "connectors.manage",
      "keys.manage",
      "audit.read",
    ])
  ).client;
}, FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => server?.stop(), FRESH_SERVER_TIMEOUT_MS);

async function assigned() {
  const root = `test${fresh()}`;
  const name = `entries-${root}`;
  const bundle = connectorBundle(name, root, root);
  expect((await owner.installPlugin(bundle)).status).toBe(201);
  const host = await linkedHost(server, name);
  expect((await owner.assignConnector(name, host.id)).status).toBe(200);
  const key = await connectorKey(server, host, name);
  return { name, host, key, bundle, type: `${root}.entry` };
}

describe("the sandbox the host used to start a connector", () => {
  it("shows the current host report before registration and on registration reads, replacing the warning after a sandboxed start", async () => {
    const { name, host, key } = await assigned();
    const control = () => owner.getConnectorControl(name);
    expect((await control()).data).toMatchObject({
      registration: null,
      host_sandbox: null,
    });
    const self = await host.client.connectorHostSelf();
    expect(self.data.connectors[0]).toMatchObject({
      key_id: key.id,
      key_minted: true,
      sandbox_start_sequence: 0,
    });
    for (let attempt = 0; attempt < 2; attempt++) {
      const report = await host.client.reportConnectorSandbox(name, {
        key_id: self.data.connectors[0].key_id,
        mode: "off",
        start_sequence: 1,
      });
      expect(report.status, JSON.stringify(report.error)).toBe(200);
      expect(report.data).toEqual(off);
      await expectMatchesSchema(
        "PUT",
        "/connector-hosts/self/connectors/{plugin}/sandbox",
        200,
        report.data,
      );
    }
    expect((await control()).data).toMatchObject({
      registration: null,
      host_sandbox: off,
    });
    const registered = await key.client.registerConnector({ name });
    expect(registered.status).toBe(201);
    expect(registered.data).toMatchObject({
      host_sandbox: off,
      last_run: null,
      problems: {},
      hold_expires_at: null,
    });
    const { id } = registered.data;
    expect(
      (await owner.listConnectors()).data.data.find((row) => row.id === id)
        ?.host_sandbox,
    ).toEqual(off);
    expect((await owner.getConnector(id)).data.host_sandbox).toEqual(off);
    const next = await host.client.reportConnectorSandbox(name, {
      key_id: key.id,
      mode: "on",
      start_sequence: 2,
    });
    expect(next.data).toEqual(on);
    expect((await control()).data.host_sandbox).toEqual(on);
    expect((await owner.getConnector(id)).data.host_sandbox).toEqual(on);
    const audit = await owner.listAudit({
      action: "connector_host.sandbox",
      resource_id: name,
    });
    expect(audit.data.data.map((entry) => entry.details)).toEqual([
      { host: host.id, mode: "on" },
      { host: host.id, mode: "off" },
    ]);
  });

  it("orders starts by sequence and audits only changes of mode", async () => {
    const { name, host, key } = await assigned();
    const report = (start_sequence: number, mode: "on" | "off") =>
      host.client.reportConnectorSandbox(name, {
        key_id: key.id,
        start_sequence,
        mode,
      });
    const history = async () =>
      (
        await owner.listAudit({
          action: "connector_host.sandbox",
          resource_id: name,
        })
      ).data.data;
    expect((await report(1, "off")).data).toEqual(off);
    expect((await report(2, "on")).data).toEqual(on);
    const changes = await history();
    expect(changes.map((entry) => entry.details)).toEqual([
      { host: host.id, mode: "on" },
      { host: host.id, mode: "off" },
    ]);
    const conflict = async (sequence: number, mode: "on" | "off") => {
      const rejected = await report(sequence, mode);
      expect(rejected.status).toBe(409);
      expect(rejected.error?.error.code).toBe("conflict");
      await expectMatchesSchema(
        "PUT",
        "/connector-hosts/self/connectors/{plugin}/sandbox",
        409,
        rejected.error,
      );
    };
    await conflict(1, "off");
    await conflict(2, "off");
    const sequence = async () =>
      (await host.client.connectorHostSelf()).data.connectors[0]
        .sandbox_start_sequence;
    expect(await sequence()).toBe(2);
    expect((await owner.getConnectorControl(name)).data.host_sandbox).toEqual(
      on,
    );
    const last = Number.MAX_SAFE_INTEGER;
    expect((await report(last, "on")).status).toBe(200);
    expect(await sequence()).toBe(last);
    await conflict(last - 1, "off");
    await conflict(last - 1, "on");
    const retry = await report(last, "on");
    expect(retry.status).toBe(200);
    expect(retry.data).toEqual(on);
    expect((await owner.getConnectorControl(name)).data.host_sandbox).toEqual(
      on,
    );
    expect(await sequence()).toBe(last);
    expect(await history()).toEqual(changes);
  });

  it("preserves a full checkpoint, its exact integer cursor, agreements, hold and run when the host reports alongside an owner reset", async () => {
    const { name, host, key, type } = await assigned();
    const own = key.client;
    const registered = await own.registerConnector({ name });
    expect(registered.status).toBe(201);
    const { id } = registered.data;
    const process = "reader";
    const hold = await own.takeConnectorHold(id, process);
    expect(hold.status).toBe(200);
    const report = (start_sequence: number, mode: "on" | "off") =>
      host.client.reportConnectorSandbox(name, {
        key_id: key.id,
        mode,
        start_sequence,
      });
    expect((await report(1, "off")).data).toEqual(off);

    // JavaScript rounds this cursor when parsing JSON.
    const stateUrl = `${server.apiUrl}/connectors/${id}/state`;
    const headers = {
      authorization: `Bearer ${key.key}`,
      "content-type": "application/json",
    };
    const saved = await fetch(stateUrl, {
      method: "PUT",
      headers,
      body: '{"process":"reader","state":{"cursor":9007199254740993},"problems":{"service":"Waiting for a page."}}',
    });
    expect(saved.status).toBe(200);
    const read = async () => {
      const response = await fetch(stateUrl, { headers });
      expect(response.status).toBe(200);
      const raw = await response.text();
      expect(raw).toMatch(/"cursor"\s*:\s*9007199254740993\s*[,}]/);
      return JSON.parse(raw);
    };
    const checkpoint = await read();
    expect(checkpoint).toEqual({
      state: { cursor: expect.any(Number) },
      problems: { service: "Waiting for a page." },
      updated_at: expect.any(String),
      restored_at: null,
      restored_event_id: null,
    });
    const item = await own.createItem({
      type,
      properties: { note: "First page" },
    });
    expect(item.status).toBe(201);
    const agreement = await own.writeConnectorAgreements(id, {
      process,
      set: [
        {
          item_id: item.data.item.id,
          waiting: true,
          record: { page: "first" },
        },
      ],
    });
    expect(agreement.data.written).toBe(1);
    const agreements = () => own.listConnectorAgreements(id);
    const before = (await agreements()).data.data;
    expect(before).toHaveLength(1);
    const time = new Date().toISOString();
    const run = await own.reportConnectorRun({
      outcome: "succeeded",
      started_at: time,
      finished_at: time,
      summary: "Read first page.",
    });
    expect(run.status).toBe(201);
    const activity = {
      problems: { service: "Waiting for a page." },
      hold_expires_at: hold.data.expires_at,
      last_run: run.data,
    };
    expect((await owner.getConnector(id)).data).toMatchObject({
      ...activity,
      host_sandbox: off,
    });
    expect((await report(2, "on")).data).toEqual(on);
    expect(await read()).toEqual(checkpoint);
    expect((await agreements()).data.data).toEqual(before);
    expect((await own.getConnector(id)).data).toMatchObject({
      ...activity,
      host_sandbox: on,
    });

    const [reset, reported] = await Promise.all([
      owner.deleteConnectorState(id),
      report(3, "off"),
    ]);
    expect(reset.status).toBe(200);
    expect(reported.data).toEqual(off);
    expect((await own.getConnectorState(id)).data).toEqual({
      state: {},
      problems: {},
      updated_at: null,
      restored_at: null,
      restored_event_id: null,
    });
    expect((await agreements()).data.data).toEqual([]);
    expect((await owner.getConnector(id)).data).toMatchObject({
      hold_expires_at: hold.data.expires_at,
      last_run: run.data,
      problems: {},
      host_sandbox: off,
    });
    expect((await own.listConnectorRuns(id)).data.data).toEqual([run.data]);
  });

  it("accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall", async () => {
    const { name, host, key, bundle } = await assigned();
    const other = await linkedHost(server, "Second machine");
    const body = { key_id: key.id, mode: "off", start_sequence: 1 };
    const report = (client: MarfaClient, keyId: string) =>
      client.reportConnectorSandbox(name, { ...body, key_id: keyId });
    const status = async () =>
      (await owner.getConnectorControl(name)).data.host_sandbox;
    const sequence = async (client: MarfaClient) =>
      (await client.connectorHostSelf()).data.connectors[0]
        .sandbox_start_sequence;
    const witness = await report(host.client, key.id);
    expect(witness.data).toEqual(off);
    expect(await sequence(host.client)).toBe(1);
    for (const client of [owner, key.client]) {
      const denied = await client.reportConnectorSandbox(name, body);
      expect(denied.status).toBe(403);
      expect(denied.error?.error.code).toBe("forbidden");
    }
    const anonymous = new MarfaClient({ baseUrl: server.apiUrl });
    const unauthenticated = await anonymous.reportConnectorSandbox(name, body);
    expect(unauthenticated.status).toBe(401);
    expect(unauthenticated.error?.error.code).toBe("unauthorized");
    for (const invalid of [
      {},
      { mode: "on", start_sequence: 1 },
      { key_id: key.id, start_sequence: 1 },
      { ...body, key_id: 1 },
      { key_id: key.id, mode: "on" },
      ...[null, "1", 0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1].map(
        (start_sequence) => ({ ...body, start_sequence }),
      ),
      { ...body, key_id: "" },
      { ...body, mode: "unknown" },
      { ...body, warning: "ignored?" },
    ]) {
      const denied = await host.client.reportConnectorSandbox(name, invalid);
      expect(denied.status).toBe(400);
      expect(denied.error?.error.code).toBe("validation_error");
    }
    const newKey = await connectorKey(server, host, name);
    expect(await status()).toBeNull();
    expect(await sequence(host.client)).toBe(0);
    for (const denied of [
      await report(host.client, key.id),
      await report(other.client, newKey.id),
      await host.client.reportConnectorSandbox("missing-plugin", body),
    ]) {
      expect(denied.status).toBe(404);
      expect(denied.error?.error.code).toBe("plugin_not_found");
    }
    expect(await status()).toBeNull();
    expect((await report(host.client, newKey.id)).data).toEqual(off);
    expect((await owner.assignConnector(name, other.id)).status).toBe(200);
    expect(await status()).toBeNull();
    expect(await sequence(other.client)).toBe(0);
    const moved = await connectorKey(server, other, name);
    expect((await report(host.client, moved.id)).status).toBe(404);
    expect((await report(other.client, moved.id)).data).toEqual(off);
    expect(await sequence(other.client)).toBe(1);
    expect((await owner.revokeKey(moved.id)).status).toBe(200);
    expect((await report(other.client, moved.id)).status).toBe(404);
    expect(await status()).toBeNull();
    expect(await sequence(other.client)).toBe(0);
    const live = await connectorKey(server, other, name);
    expect((await report(other.client, live.id)).data).toEqual(off);
    expect((await owner.removePlugin(name)).status).toBe(200);
    expect((await owner.installPlugin(bundle)).status).toBe(201);
    expect((await owner.assignConnector(name, other.id)).status).toBe(200);
    expect((await report(other.client, live.id)).status).toBe(404);
    expect(await status()).toBeNull();
    expect(await sequence(other.client)).toBe(0);
    const installed = await connectorKey(server, other, name);
    expect((await report(other.client, installed.id)).data).toEqual(off);
    expect((await owner.revokeKey(other.keyId)).status).toBe(200);
    const revoked = await report(other.client, installed.id);
    expect(revoked.status).toBe(401);
    expect(revoked.error?.error.code).toBe("unauthorized");
    expect(await status()).toBeNull();
  });

  it("starts the sequence again when the assigned host redeems a new link", async () => {
    const { name, host, key } = await assigned();
    const report = (
      client: MarfaClient,
      key_id: string,
      start_sequence: number,
      mode: "on" | "off",
    ) => client.reportConnectorSandbox(name, { key_id, start_sequence, mode });
    expect((await report(host.client, key.id, 7, "off")).data).toEqual(off);
    const local = new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    });
    const link = await local.linkConnectorHost(host.id);
    expect(link.status).toBe(200);
    const redeemed = await owner.redeemConnectorLink({ code: link.data.code });
    expect(redeemed.status).toBe(201);
    const linked = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: redeemed.data.key,
    });
    expect((await report(host.client, key.id, 8, "off")).status).toBe(401);
    expect((await key.client.getCurrentKey()).status).toBe(401);
    expect(
      (await owner.getConnectorControl(name)).data.host_sandbox,
    ).toBeNull();
    expect((await linked.connectorHostSelf()).data.connectors[0]).toMatchObject(
      { key_minted: false, sandbox_start_sequence: 0 },
    );
    expect((await report(linked, key.id, 1, "on")).status).toBe(404);
    const again = await connectorKey(server, { ...host, client: linked }, name);
    expect((await report(linked, again.id, 1, "on")).data).toEqual(on);
  });
});
