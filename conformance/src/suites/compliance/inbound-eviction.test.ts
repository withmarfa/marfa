import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { InboundDeliveryRow } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { codeOf, idOf, send } from "../../utils/inbound-sender.js";
import { connectorOn } from "../../utils/registered-connector.js";

// Every body below has three digits, so a receipt's charge is its body plus one fixed amount of headers.
const SMALL = 100;

interface Registration {
  readonly client: MarfaClient;
  id: string;
}

describe("the retained bytes of a registration, when handled deliveries make room", () => {
  let server: FreshServer;
  let each: number;
  let serial = 0;

  beforeAll(async () => {
    server = await bootFreshServer("inbound-evict-bytes", {
      MARFA_RATE_LIMIT_ENABLED: "false",
      MARFA_INBOUND_HANDLED_RETENTION_DAYS: "0",
      MARFA_INBOUND_PENDING_RETENTION_DAYS: "0",
    });
    const probe = await registration("probe");
    const made = await endpointOf(probe);
    idOf(await send(server.apiUrl, made, "x".repeat(SMALL)));
    const [row] = await held(probe);
    if (row === undefined) throw new Error("the probe was not kept");
    each = charge(row);
    expect(3 * each + SMALL).toBeLessThan(1000);
    await server.restart({
      env: { MARFA_INBOUND_RETAINED_BYTES: String(4 * each) },
    });
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server.stop();
  }, 2 * FRESH_SERVER_TIMEOUT_MS);

  function charge(row: InboundDeliveryRow): number {
    const headers = row.headers.reduce(
      (sum, [name, value]) =>
        sum + Buffer.byteLength(name) + Buffer.byteLength(value),
      0,
    );
    return row.size + Buffer.byteLength(row.query) + headers;
  }

  // A restarted server answers at another address, so the client is made when it is used.
  async function registration(label: string): Promise<Registration> {
    serial += 1;
    const connector = await connectorOn(server, `${label}-${String(serial)}`);
    return {
      get client() {
        return new MarfaClient({
          baseUrl: server.apiUrl,
          apiKey: connector.key,
        });
      },
      id: connector.id,
    };
  }

  async function endpointOf(owner: Registration): Promise<string> {
    const made = await owner.client.createInboundEndpoint(owner.id);
    expect(made.status).toBe(201);
    return made.data.path;
  }

  async function held(owner: Registration): Promise<InboundDeliveryRow[]> {
    const listed = await owner.client.listInboundDeliveries(owner.id, {
      state: "any",
    });
    expect(listed.status).toBe(200);
    return listed.data.data;
  }

  async function handle(owner: Registration, id: string): Promise<void> {
    const marked = await owner.client.markInboundDeliveriesHandled(owner.id, {
      ids: [id],
      outcome: "processed",
    });
    expect(marked.status).toBe(200);
    // The handled order is told by the time of handling, so each mark gets a time of its own.
    await server.advanceClock(1000);
  }

  async function fill(path: string): Promise<string[]> {
    const ids: string[] = [];
    for (let at = 0; at < 4; at++) {
      ids.push(idOf(await send(server.apiUrl, path, "x".repeat(SMALL))));
    }
    return ids;
  }

  const sized = (charged: number) => "y".repeat(charged - (each - SMALL));

  it("removes only as many of the oldest handled deliveries as a receipt's bytes need, in the order they were handled", async () => {
    const owner = await registration("evict-bytes");
    const path = await endpointOf(owner);
    const [a, b, c, d] = (await fill(path)) as [string, string, string, string];
    // The witness: with the four unhandled, the receipt that needs three of them gone is refused.
    const refused = await send(server.apiUrl, path, sized(3 * each));
    expect(refused.status).toBe(503);
    expect(codeOf(refused)).toBe("inbound_unavailable");
    expect((await held(owner)).map((row) => row.id)).toEqual([a, b, c, d]);

    for (const id of [b, d, a, c]) await handle(owner, id);
    const taken = idOf(await send(server.apiUrl, path, sized(3 * each)));
    expect((await held(owner)).map((row) => row.id)).toEqual([c, taken]);
  });

  it("refuses a receipt and removes nothing when the unhandled deliveries leave too few bytes, and takes a smaller one by removing the handled ones", async () => {
    const owner = await registration("evict-bytes-mixed");
    const path = await endpointOf(owner);
    const [u1, u2, h1, h2] = (await fill(path)) as [
      string,
      string,
      string,
      string,
    ];
    await handle(owner, h1);
    await handle(owner, h2);

    for (let attempt = 0; attempt < 2; attempt++) {
      const refused = await send(server.apiUrl, path, sized(3 * each));
      expect(refused.status).toBe(503);
      expect(codeOf(refused)).toBe("inbound_unavailable");
      expect(refused.headers["retry-after"]).toMatch(/^[1-9]\d*$/);
      expect((await held(owner)).map((row) => row.id)).toEqual([
        u1,
        u2,
        h1,
        h2,
      ]);
    }

    // The witness: the same registration, one byte under what the unhandled leave, takes it.
    const taken = idOf(await send(server.apiUrl, path, sized(2 * each)));
    expect((await held(owner)).map((row) => row.id)).toEqual([u1, u2, taken]);
  });

  it("refuses a receipt whose own charge passes the retained bytes, and removes nothing", async () => {
    const owner = await registration("evict-bytes-huge");
    const path = await endpointOf(owner);
    const ids = await fill(path);
    for (const id of ids) await handle(owner, id);
    // The charge, 4 * each + 1, is over the limit with every delivery gone.
    const refused = await send(server.apiUrl, path, sized(4 * each + 1));
    expect(refused.status).toBe(503);
    expect(codeOf(refused)).toBe("inbound_unavailable");
    expect((await held(owner)).map((row) => row.id)).toEqual(ids);
    // The witness: a receipt at exactly the limit takes every handled delivery's place.
    const taken = idOf(await send(server.apiUrl, path, sized(4 * each)));
    expect((await held(owner)).map((row) => row.id)).toEqual([taken]);
  });
});
