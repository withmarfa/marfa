import { once } from "node:events";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { createNote } from "../../generators/items.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { PUBLIC_ONLY } from "../../utils/own-blob-server.js";
import { pollUntil } from "../../utils/wait.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

// The run's own server allows private addresses, because every other webhook fixture delivers to a receiver on loopback, so this file boots a server with the setting at its default. A name is checked at registration and again at every attempt; the second is reachable only by registering under a server that allows private addresses and then starting the same data again under one that does not.
const SETTING = "allow_private_addresses";
const SEED = "MARFA_ALLOW_PRIVATE_ADDRESSES";
let server: FreshServer | undefined;
let working: MarfaClient;
let receiver: Receiver;
const special = [
  "::",
  "::1",
  "fc00::1",
  "fe80::1",
  "ff02::1",
  "4000::1",
  "2001:100::1",
  "2002:7f00:1::1",
  "2002:a00:1::1",
  "2002:808:808::1",
  "2001::1",
  "2001:2::1",
  "2001:10::1",
  "2001:db8::1",
  "3fff::1",
  "64:ff9b::7f00:1",
  "64:ff9b::a00:1",
  "64:ff9b:1::7f00:1",
  "64:ff9b:1::808:808",
  "::127.0.0.1",
  "::ffff:10.0.0.1",
  "100::1",
  "100:0:0:1::1",
  "5f00::1",
];

beforeAll(async () => {
  server = await bootFreshServer("webhook-addresses", PUBLIC_ONLY);
  working = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  receiver = await startReceiver();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await receiver.close();
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("webhook addresses", () => {
  it.each(special)(
    "refuses special-purpose IPv6 %s at registration",
    async (ip) => {
      const result = await working.createWebhook({
        url: `http://[${ip}]/hook`,
        events: ["item.created"],
      });
      try {
        expect(result.status).toBe(400);
      } finally {
        if (result.status === 201) await working.deleteWebhook(result.data.id);
      }
    },
  );

  it(
    "refuses special-purpose IPv6 at every delivery",
    async () => {
      await server!.restart({ env: { [SEED]: "true" } });
      working = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: server!.workingKey,
      });
      const ids: string[] = [];
      for (const ip of special) {
        const created = await working.createWebhook({
          url: `http://[${ip}]/hook`,
          events: ["item.created"],
        });
        expect(created.status).toBe(201);
        ids.push(created.data.id);
      }
      await server!.restart();
      working = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: server!.workingKey,
      });
      try {
        expect((await working.createItem(createNote())).status).toBe(201);
        for (const id of ids) {
          await expect
            .poll(
              async () =>
                (await working.listWebhookDeliveries(id)).data.data[0],
              { timeout: 30000 },
            )
            .toMatchObject({
              status: "failed",
              attempt: 1,
              error: "The receiver's address is not public.",
            });
        }
      } finally {
        for (const id of ids) await working.deleteWebhook(id);
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
  it("refuses a subscription naming a loopback, private or link-local address", async () => {
    const port = new URL(receiver.url).port;
    for (const url of [
      receiver.url,
      `http://[::1]:${port}/hook`,
      `http://[::ffff:127.0.0.1]:${port}/hook`,
      "http://10.0.0.1/hook",
      "http://169.254.169.254/latest/meta-data",
    ]) {
      const refused = await working.createWebhook({
        url,
        events: ["item.created"],
      });
      expect(refused.status, url).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.message, url).toContain(SETTING);
    }
  });

  it("refuses a subscription naming a unique-local, carrier-grade NAT, unspecified or multicast address", async () => {
    for (const url of [
      "http://[fc00::1]/hook",
      "http://[fd12:3456:789a::1]/hook",
      "http://100.64.0.1/hook",
      "http://0.0.0.0/hook",
      "http://[::]/hook",
      "http://224.0.0.1/hook",
    ]) {
      const refused = await working.createWebhook({
        url,
        events: ["item.created"],
      });
      expect(refused.status, url).toBe(400);
      expect(refused.error?.error.code, url).toBe("validation_error");
    }
  });

  it("refuses a subscription whose host name resolves to an address that is not public, naming the setting", async () => {
    const port = new URL(receiver.url).port;
    for (const url of [
      `http://localhost:${port}/hook`,
      `https://localhost:${port}/hook`,
    ]) {
      const refused = await working.createWebhook({
        url,
        events: ["item.created"],
      });
      expect(refused.status, url).toBe(400);
      expect(refused.error?.error.code, url).toBe("validation_error");
      expect(refused.error?.error.message, url).toContain(SETTING);
    }
    expect((await working.listWebhooks()).data.data).toEqual([]);
  });

  it("accepts a name that does not resolve, which delivery looks up again", async () => {
    // The witness for the refusals above: the same door takes a name that
    // answers nothing.
    const created = await working.createWebhook({
      url: "http://receiver.invalid/hook/unresolved",
      events: ["item.created"],
    });
    expect(created.status).toBe(201);
    await working.deleteWebhook(created.data.id);
  });

  it("refuses non-global IPv6 and accepts global addresses and public IPv4 translations", async () => {
    for (const url of [
      "http://[::10.0.0.1]/hook",
      "http://[::a00:1]/hook",
      "http://[fc00::1]/hook",
      "http://[fe80::1]/hook",
      "http://[ff02::1]/hook",
      "http://[2001:db8::1]/hook",
      "http://[4000::1]/hook",
    ]) {
      const refused = await working.createWebhook({
        url,
        events: ["item.created"],
      });
      expect(refused.status, url).toBe(400);
      expect(refused.error?.error.code, url).toBe("validation_error");
    }
    // The witness: a global address is accepted on the same door.
    for (const ip of [
      "2606:4700:4700::1111",
      "2001:1::1",
      "2001:1::2",
      "2001:1::3",
      "2001:3::1",
      "2001:4:112::1",
      "2001:20::1",
      "2001:30::1",
      "64:ff9b::808:808",
      "::8.8.8.8",
      "::ffff:8.8.8.8",
    ]) {
      const accepted = await working.createWebhook({
        url: `http://[${ip}]/hook`,
        events: ["item.created"],
      });
      expect(accepted.status, ip).toBe(201);
      await working.deleteWebhook(accepted.data.id);
    }
  });

  it("refuses a subscription naming an address in the machine's own IPv6 network, and takes an IPv4 address the machine holds", async () => {
    const own = [
      "[2a00:1450:4009:80b::5]",
      "[2a00:1450:4009:80b:ffff::1]",
      // Its interface has a 64-bit prefix, which counts as 56 bits.
      "[2a00:1450:4009:8ff::1]",
      // Its interface has a 128-bit prefix, which counts as 56 bits.
      "[2a01:4f8:10a:1::7]",
      // Its interface has a 20-bit prefix, which counts as 48 bits.
      "[2606:4700:4700:9::1]",
    ];
    const others = [
      "93.184.216.34",
      "[::ffff:93.184.216.34]",
      "[64:ff9b::5db8:d822]",
      "[2a00:1450:4009:90b::1]",
      "[2a01:4f8:10a:101::1]",
      "[2606:4700:4701::1]",
    ];
    const register = (host: string) =>
      working.createWebhook({
        url: `http://${host}/hook`,
        events: ["item.created"],
      });
    const taken = async (host: string) => {
      const accepted = await register(host);
      expect(accepted.status, host).toBe(201);
      await working.deleteWebhook(accepted.data.id);
    };
    await server!.setFault(
      "interfaces=93.184.216.34/24,2a00:1450:4009:80b::5/64,2a01:4f8:10a:1::5/128,2606:4700:4700::5/20",
    );
    try {
      for (const host of own) {
        const refused = await register(host);
        expect(refused.status, host).toBe(400);
        expect(refused.error?.error.code, host).toBe("validation_error");
        expect(refused.error?.error.message, host).toContain(SETTING);
      }
      for (const host of others) await taken(host);
      // The witness: the same addresses while no interface is in their prefix.
      await server!.setFault("interfaces=127.0.0.1/8,::1/128");
      for (const host of own) await taken(host);
    } finally {
      await server!.clearFault();
    }
  });

  it("delivers to a name only at its addresses outside the machine's own IPv6 network, and sends nothing where none is left", async ({
    signal,
  }) => {
    const connections = { ipv4: 0, ipv6: 0 };
    const listening = async (
      family: keyof typeof connections,
      host: string,
      port: number,
    ) => {
      const listener = createServer((_req, res) => res.writeHead(204).end());
      listener.on("connection", () => (connections[family] += 1));
      await once(listener.listen(port, host), "listening");
      return listener;
    };
    const ipv4 = await listening("ipv4", "127.0.0.1", 0);
    const { port } = ipv4.address() as AddressInfo;
    const ipv6 = await listening("ipv6", "::1", port);
    const inPrefix = "2a00:1450:4009:80b::1>::1";
    const outside = "93.184.216.34>127.0.0.1";
    const resolvesTo = (answers: string) =>
      server!.setFault(`resolve:near.test=${answers}`);
    const register = () =>
      working.createWebhook({
        url: `http://near.test:${String(port)}/hook`,
        events: ["item.created"],
      });
    await resolvesTo(`${inPrefix},${outside}`);
    await server!.setFault("interfaces=2a00:1450:4009:90b::5/64");
    const created = await register();
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    let sent = 0;
    const delivery = async () => {
      sent += 1;
      expect((await working.createItem(createNote())).status).toBe(201);
      return pollUntil(
        `delivery ${String(sent)} to be settled`,
        async () => {
          const log = await working.listWebhookDeliveries(created.data.id);
          expect(log.ok).toBe(true);
          const row = log.data.data[0];
          return log.data.data.length === sent && row?.status !== "pending"
            ? row
            : undefined;
        },
        signal,
      );
    };
    try {
      // The witness: the first address is used while no interface is in its prefix.
      expect((await delivery()).status).toBe("succeeded");
      expect(connections).toEqual({ ipv4: 0, ipv6: 1 });

      await server!.setFault(
        "interfaces=93.184.216.34/24,2a00:1450:4009:80b::5/64",
      );
      expect((await delivery()).status).toBe("succeeded");
      expect(connections).toEqual({ ipv4: 1, ipv6: 1 });
      const mixed = await register();
      expect(mixed.status, JSON.stringify(mixed.error)).toBe(201);
      await working.deleteWebhook(mixed.data.id);

      for (const answers of [
        inPrefix,
        `${inPrefix},10.0.0.1>127.0.0.1`,
        `${inPrefix},${outside},10.0.0.1>127.0.0.1`,
      ]) {
        await resolvesTo(answers);
        expect((await register()).status, answers).toBe(400);
        expect(await delivery(), answers).toMatchObject({
          status: "failed",
          error: "The receiver's address is not public.",
          attempt: 1,
        });
      }
      expect(connections).toEqual({ ipv4: 1, ipv6: 1 });
    } finally {
      await working.deleteWebhook(created.data.id);
      await server!.clearFault();
      ipv4.close();
      ipv6.close();
    }
  });

  it("records that an address in the machine's own IPv6 network was not tried when the receiver cannot be reached at the others", async ({
    signal,
  }) => {
    const gone = createServer();
    await once(gone.listen(0, "127.0.0.1"), "listening");
    const { port } = gone.address() as AddressInfo;
    gone.close();
    await once(gone, "close");
    await server!.setFault(
      "resolve:near.test=2a00:1450:4009:80b::1>127.0.0.1,93.184.216.34>127.0.0.1",
    );
    const firstAttempt = async () => {
      const created = await working.createWebhook({
        url: `http://near.test:${String(port)}/hook`,
        events: ["item.created"],
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
      expect((await working.createItem(createNote())).status).toBe(201);
      const row = await pollUntil(
        "an attempt to be recorded",
        async () => {
          const log = await working.listWebhookDeliveries(created.data.id);
          const [delivery] = log.data.data;
          return delivery?.error ? delivery : undefined;
        },
        signal,
      );
      await working.deleteWebhook(created.data.id);
      return { status: row.status, error: row.error };
    };
    try {
      // The witness: no address is left out while no interface is in its prefix.
      await server!.setFault("interfaces=2a00:1450:4009:90b::5/64");
      expect(await firstAttempt()).toEqual({
        status: "pending",
        error: "The receiver could not be reached.",
      });
      await server!.setFault("interfaces=2a00:1450:4009:80b::5/64");
      expect(await firstAttempt()).toEqual({
        status: "pending",
        error: `The receiver could not be reached. Its address in this server's own IPv6 network was not tried, because ${SETTING} is false.`,
      });
    } finally {
      await server!.clearFault();
    }
  });

  it("refuses to point a subscription at an address that is not public, leaving the stored url", async () => {
    const stored = "http://receiver.invalid/hook/stored";
    const created = await working.createWebhook({
      url: stored,
      events: ["item.trashed"],
    });
    expect(created.status).toBe(201);
    try {
      for (const url of [
        receiver.url,
        "http://10.0.0.1/hook",
        "http://[::ffff:127.0.0.1]/hook",
        `http://localhost:${new URL(receiver.url).port}/hook`,
      ]) {
        const refused = await working.updateWebhook(created.data.id, { url });
        expect(refused.status, url).toBe(400);
        expect(refused.error?.error.code, url).toBe("validation_error");
        expect((await working.getWebhook(created.data.id)).data.url).toBe(
          stored,
        );
      }
      // The witness: the same door accepts a name that does not resolve.
      const accepted = await working.updateWebhook(created.data.id, {
        url: "http://receiver.invalid/hook/moved",
      });
      expect(accepted.status).toBe(200);
    } finally {
      await working.deleteWebhook(created.data.id);
    }
  });

  it(
    "sends nothing to a name that resolves to loopback, records why, and gives up at once",
    async ({ signal }) => {
      const port = new URL(receiver.url).port;
      // Registered under a server that allows it, as a name that resolved
      // elsewhere would have been, and then met by one that does not.
      await server!.restart({ env: { [SEED]: "true" } });
      working = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: server!.workingKey,
      });
      const created = await working.createWebhook({
        url: `http://localhost:${port}/hook/by-name`,
        events: ["item.created"],
      });
      expect(created.status).toBe(201);

      await server!.restart();
      working = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: server!.workingKey,
      });
      const note = await working.createItem(
        createNote({ properties: { body: "to a name on loopback" } }),
      );
      expect(note.ok).toBe(true);

      // A delivery is queued before it is attempted, and is settled once it
      // has been.
      const delivery = await pollUntil(
        "the delivery to be settled as failed",
        async () => {
          const log = await working.listWebhookDeliveries(created.data.id);
          expect(log.ok).toBe(true);
          const row = log.data.data[0];
          return row?.status === "failed" ? row : undefined;
        },
        signal,
      );
      expect(delivery).toMatchObject({
        status: "failed",
        error: "The receiver's address is not public.",
        attempt: 1,
      });
      expect(receiver.received).toHaveLength(0);
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
