import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { codeOf, idOf, openBody, send } from "../../utils/inbound-sender.js";
import {
  cleanup,
  createTestContext,
  getManagementClient,
} from "../../utils/setup.js";
import { connectorFor, connectorOn } from "../../utils/registered-connector.js";

// A race that lands one way proves nothing, so each test asserts the set of answers the rule permits.

let ctx: TestContext;
let auditor: MarfaClient;

beforeAll(async () => {
  ({ ctx, client: auditor } = await createTestContext(
    "compliance",
    "connector-races",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

const ROUNDS = 3;

async function registered(
  label: string,
): Promise<{ client: MarfaClient; id: string }> {
  const held = await connectorFor(ctx, label);
  return { client: held.client, id: held.id };
}

describe("registrations and holds taken together", () => {
  it("answers one 201 and one 200, with one id, when a key registers twice at once", async () => {
    for (let round = 0; round < ROUNDS; round++) {
      const own = (
        await connectorFor(ctx, `register-${String(round)}`, {
          register: false,
        })
      ).client;
      const names = [`${ctx.runId} first`, `${ctx.runId} second`];
      const answers = await Promise.all(
        names.map((name) => own.registerConnector({ name })),
      );
      expect(answers.map((a) => a.status).sort()).toEqual([200, 201]);
      const [a, b] = answers;
      expect(a?.data.id).toBe(b?.data.id);

      const mine = (await own.listConnectors()).data.data;
      expect(mine.map((row) => row.id)).toEqual([a?.data.id]);
      expect(names).toContain(mine[0]?.name);
    }
  });

  it("answers one 200 and one 404, and audits once, when a registration is removed twice at once", async () => {
    for (let round = 0; round < ROUNDS; round++) {
      const { client, id } = await registered(`remove-${String(round)}`);
      const answers = await Promise.all([
        client.deleteConnector(id),
        getManagementClient().deleteConnector(id),
      ]);
      expect(answers.map((a) => a.status).sort()).toEqual([200, 404]);
      const lost = answers.find((a) => a.status === 404);
      expect(lost?.error?.error.code).toBe("connector_not_found");

      expect((await getManagementClient().getConnector(id)).status).toBe(404);
      const audited = await auditor.listAudit({
        resource_id: id,
        action: "connector.delete",
      });
      expect(audited.data.data).toHaveLength(1);
    }
  });

  it("gives the hold to exactly one of two processes that take it at once", async () => {
    for (let round = 0; round < ROUNDS; round++) {
      const { client, id } = await registered(`hold-${String(round)}`);
      const processes = [randomUUID(), randomUUID()];
      const answers = await Promise.all(
        processes.map((process) => client.takeConnectorHold(id, process)),
      );
      expect(answers.map((a) => a.status).sort()).toEqual([200, 409]);
      const won = answers.find((a) => a.status === 200);
      const lost = answers.find((a) => a.status === 409);
      expect(lost?.error?.error.code).toBe("connector_held");
      expect(lost?.error?.error.details?.["expires_at"]).toBe(
        won?.data.expires_at,
      );
      expect((await client.getConnector(id)).data.hold_expires_at).toBe(
        won?.data.expires_at,
      );
      // The witness that the winner is a holder and the loser is not: the
      // one that took it renews.
      const winner = processes[answers.indexOf(won!)];
      expect(winner).toBeDefined();
      expect((await client.takeConnectorHold(id, winner!)).data.renewed).toBe(
        true,
      );
    }
  });

  it("makes ten live endpoints and refuses the rest when twenty are asked for at once", async () => {
    const { client, id } = await registered("endpoints");
    const answers = await Promise.all(
      Array.from({ length: 20 }, () => client.createInboundEndpoint(id)),
    );
    const made = answers.filter((a) => a.status === 201);
    const refused = answers.filter((a) => a.status === 409);
    expect(made).toHaveLength(10);
    expect(refused).toHaveLength(10);
    for (const a of refused) expect(a.error?.error.code).toBe("conflict");

    const listed = (await client.listInboundEndpoints(id)).data.data;
    expect(listed.map((row) => row.id).sort()).toEqual(
      made.map((a) => a.data.id).sort(),
    );
    expect(new Set(made.map((a) => a.data.path)).size).toBe(10);
  });
});

describe("receipts that complete together on an instance that caps its backlog", () => {
  let server: FreshServer;
  let serial = 0;

  beforeAll(async () => {
    server = await bootFreshServer("inbound-race", {
      MARFA_INBOUND_BACKLOG_DELIVERIES: "2",
      MARFA_INBOUND_BACKLOG_BYTES: "4",
    });
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server.stop();
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  async function endpoint(): Promise<{
    client: MarfaClient;
    id: string;
    path: string;
  }> {
    serial += 1;
    const label = `race-${String(serial)}`;
    const connector = await connectorOn(server, label);
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status).toBe(201);
    return {
      client: connector.client,
      id: connector.id,
      path: made.data.path,
    };
  }

  async function together(path: string, count: number, size: number) {
    const open = Array.from({ length: count }, () =>
      openBody(server.apiUrl, path, size, "x"),
    );
    for (const body of open) body.finish("x".repeat(size - 1));
    return Promise.all(open.map((body) => body.answer));
  }

  it("takes no more receipts than the backlog holds in deliveries when three complete together", async () => {
    const { client, id, path } = await endpoint();
    const answers = await together(path, 3, 1);
    expect(answers.map((a) => a.status).sort()).toEqual([202, 202, 503]);
    const refused = answers.find((a) => a.status === 503);
    expect(refused === undefined ? undefined : codeOf(refused)).toBe(
      "inbound_unavailable",
    );
    const stored = await client.listInboundDeliveries(id);
    expect(stored.data.data).toHaveLength(2);
  });

  it("takes no more receipts than the backlog holds in bytes when three complete together", async () => {
    const { client, id, path } = await endpoint();
    const answers = await together(path, 3, 3);
    expect(answers.map((a) => a.status).sort()).toEqual([202, 503, 503]);
    for (const refused of answers.filter((a) => a.status === 503)) {
      expect(codeOf(refused)).toBe("inbound_unavailable");
    }
    const stored = await client.listInboundDeliveries(id);
    expect(stored.data.data.map((row) => row.size)).toEqual([3]);
  });
});

describe("receipts that complete together at a registration holding its retained count", () => {
  let server: FreshServer;
  let serial = 0;

  beforeAll(async () => {
    server = await bootFreshServer("inbound-race-retained", {
      MARFA_INBOUND_RETAINED_DELIVERIES: "3",
    });
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server.stop();
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  async function holding(kept: { handled: number; pending: number }) {
    serial += 1;
    const connector = await connectorOn(server, `race-kept-${String(serial)}`);
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status).toBe(201);
    const path = made.data.path;
    const ids: string[] = [];
    for (let at = 0; at < kept.handled + kept.pending; at++) {
      ids.push(idOf(await send(server.apiUrl, path, "x")));
    }
    const handled = ids.slice(0, kept.handled);
    if (handled.length > 0) {
      const marked = await connector.client.markInboundDeliveriesHandled(
        connector.id,
        { ids: handled, outcome: "processed" },
      );
      expect(marked.status).toBe(200);
    }
    return { client: connector.client, id: connector.id, path, ids, handled };
  }

  async function together(path: string, count: number) {
    const open = Array.from({ length: count }, () =>
      openBody(server.apiUrl, path, 1, ""),
    );
    for (const body of open) body.finish("x");
    return Promise.all(open.map((body) => body.answer));
  }

  async function listed(client: MarfaClient, id: string): Promise<string[]> {
    const rows = await client.listInboundDeliveries(id, { state: "any" });
    expect(rows.status).toBe(200);
    return rows.data.data.map((row) => row.id);
  }

  it("takes as many receipts as the unhandled deliveries leave room for and removes no unhandled delivery, when five complete together over three handled", async () => {
    const own = await holding({ handled: 3, pending: 0 });
    const answers = await together(own.path, 5);
    expect(answers.map((a) => a.status).sort()).toEqual([
      202, 202, 202, 503, 503,
    ]);
    for (const refused of answers.filter((a) => a.status === 503)) {
      expect(codeOf(refused)).toBe("inbound_unavailable");
    }
    const taken = answers.filter((a) => a.status === 202).map(idOf);
    expect((await listed(own.client, own.id)).sort()).toEqual(taken.sort());
  });

  it("keeps the unhandled delivery and takes two of three receipts that complete together over one unhandled and two handled", async () => {
    const own = await holding({ handled: 2, pending: 1 });
    const [, , pending] = own.ids as [string, string, string];
    const answers = await together(own.path, 3);
    expect(answers.map((a) => a.status).sort()).toEqual([202, 202, 503]);
    const taken = answers.filter((a) => a.status === 202).map(idOf);
    const left = await listed(own.client, own.id);
    expect(left).toHaveLength(3);
    expect(left.sort()).toEqual([pending, ...taken].sort());
  });

  it("refuses every receipt and removes nothing when three complete together over three unhandled deliveries", async () => {
    const own = await holding({ handled: 0, pending: 3 });
    const answers = await together(own.path, 3);
    expect(answers.map((a) => a.status)).toEqual([503, 503, 503]);
    expect(await listed(own.client, own.id)).toEqual(own.ids);
  });
});
