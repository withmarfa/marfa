import { createServer, type ServerResponse } from "node:http";
import type { Socket } from "node:net";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { WebhookDelivery } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DAY_MS, MINUTE_MS, movedClock } from "../../utils/moved-clock.js";
import { pollUntil } from "../../utils/wait.js";

const LIMIT = 3;
const REASON =
  "Adding this delivery would exceed the subscription's pending delivery or payload byte limit.";
/** The waits between the eight attempts of `events/retry-schedule`, in seconds. */
const WAITS_S = [1, 5, 25, 125, 625, 3125, 15625];
const LARGE = "x".repeat(20_000);

let server: FreshServer;
let clock: ReturnType<typeof movedClock>;
let hook: Hook;
let failing: Failing;
let webhookId: string;
let others: string[] = [];

interface Hook {
  url: string;
  bodies: string[];
  recover(): void;
  refuse(): void;
  hold(): void;
  close(): Promise<void>;
}

interface Failing {
  url(path: string): string;
  close(): Promise<void>;
}

async function startFailing(): Promise<Failing> {
  const receiver = createServer((req, res) => {
    req.resume();
    req.on("end", () => {
      res.writeHead(503);
      res.end("unavailable");
    });
  });
  await new Promise<void>((resolve) =>
    receiver.listen(0, "127.0.0.1", resolve),
  );
  const address = receiver.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the failing receiver did not bind to a port");
  }
  return {
    url: (path) => `http://127.0.0.1:${String(address.port)}/${path}`,
    close: () =>
      new Promise<void>((resolve) => {
        receiver.closeAllConnections();
        receiver.close(() => resolve());
      }),
  };
}

async function startHook(): Promise<Hook> {
  const bodies: string[] = [];
  const held: ServerResponse[] = [];
  const sockets = new Set<Socket>();
  let mode: "hold" | "refuse" | "answer" = "hold";
  const answer = (res: ServerResponse) => {
    if (res.writableEnded || res.destroyed) return;
    if (mode === "refuse") res.writeHead(503);
    else res.writeHead(200);
    res.end(mode === "refuse" ? "unavailable" : "ok");
  };
  const receiver = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk: Buffer) => {
      body += chunk.toString("utf8");
    });
    req.on("end", () => {
      bodies.push(body);
      if (mode === "hold") held.push(res);
      else answer(res);
    });
  });
  receiver.on("connection", (socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });
  await new Promise<void>((resolve) =>
    receiver.listen(0, "127.0.0.1", resolve),
  );
  const address = receiver.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the receiver did not bind to a port");
  }
  return {
    url: `http://127.0.0.1:${String(address.port)}/hook`,
    bodies,
    recover() {
      mode = "answer";
      for (const res of held.splice(0)) answer(res);
    },
    refuse() {
      mode = "refuse";
      for (const res of held.splice(0)) answer(res);
    },
    hold() {
      mode = "hold";
    },
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise<void>((resolve) => receiver.close(() => resolve()));
    },
  };
}

beforeAll(async () => {
  server = await bootFreshServer("webhook-backlog", {
    MARFA_WEBHOOK_BACKLOG_DELIVERIES: String(LIMIT),
  });
  clock = movedClock(server);
  await clock.pause();
  hook = await startHook();
  failing = await startFailing();
  webhookId = await subscribe(hook.url);
  others = [
    await subscribe(failing.url("repointed")),
    await subscribe(failing.url("turned-off")),
    await subscribe(failing.url("deleted")),
  ];
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await hook?.close();
  await failing?.close();
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function writer(): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
}

async function subscribe(url: string): Promise<string> {
  const created = await writer().createWebhook({
    url,
    events: ["item.created"],
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.id;
}

async function configure(changes: Record<string, number>): Promise<void> {
  const patched = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  }).patchConfig(changes);
  expect(patched.status, JSON.stringify(patched.error)).toBe(200);
}

async function write(body: string): Promise<string> {
  const note = await writer().createItem({
    type: "core.note",
    properties: { body },
  });
  expect(note.ok, JSON.stringify(note.error)).toBe(true);
  return note.data.item.id;
}

async function deliveries(id = webhookId): Promise<WebhookDelivery[]> {
  const listed = await writer().listWebhookDeliveries(id, {
    limit: 100,
  });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data;
}

// Scheduling continues after the item write returns.
const recorded = (count: number, signal: AbortSignal) =>
  pollUntil(
    `${String(count)} deliveries to be recorded`,
    async () => {
      const rows = await deliveries();
      return rows.length >= count ? rows : undefined;
    },
    signal,
  );

const withStatus = (rows: WebhookDelivery[], status: string) =>
  rows.filter((row) => row.status === status);

async function attentionEntries(): Promise<
  { kind: string; reference: string }[]
> {
  const answer = await controlRequest(server.controlSocket, "/attention");
  expect(answer.status).toBe(200);
  return (answer.body as { data: { kind: string; reference: string }[] }).data;
}

const listedInAttention = async (id = webhookId) =>
  (await attentionEntries()).some(
    (entry) => entry.kind === "webhook" && entry.reference === id,
  );

describe("a webhook whose receiver never answers", () => {
  const unsent: string[] = [];

  // A second run counts the first run's queued and canceled rows again.
  it(
    "records a delivery past a subscription's pending limit as canceled, with the reason",
    { retry: 0 },
    async ({ signal }) => {
      for (let n = 0; n < LIMIT; n += 1) await write(`queued ${String(n)}`);
      await pollUntil(
        "the first attempt to reach the receiver",
        async () => (hook.bodies.length > 0 ? true : undefined),
        signal,
      );
      for (let n = 0; n < 2; n += 1)
        unsent.push(await write(`past ${String(n)}`));
      const rows = await recorded(LIMIT + 2, signal);
      expect(withStatus(rows, "pending")).toHaveLength(LIMIT);
      const canceled = withStatus(rows, "canceled");
      expect(canceled).toHaveLength(2);
      for (const row of canceled) {
        expect(row.error).toBe(REASON);
        expect(row.attempt).toBe(0);
      }
    },
  );

  // A second run counts the canceled rows of the cases before it again.
  it(
    "keeps the pending deliveries a lowered limit leaves over it, across a restart",
    { retry: 0, timeout: FRESH_SERVER_TIMEOUT_MS },
    async ({ signal }) => {
      await configure({ webhook_backlog_deliveries: 1 });
      await server.restart();
      await clock.pause();
      unsent.push(await write("past a lowered limit"));
      const rows = await recorded(LIMIT + 3, signal);
      expect(withStatus(rows, "pending")).toHaveLength(LIMIT);
      expect(withStatus(rows, "canceled")).toHaveLength(3);
    },
  );

  // A failed try leaves the limit lowered, the receiver refusing and the clock moved on.
  it(
    "goes on attempting the pending deliveries a lowered limit leaves over it",
    { retry: 0, timeout: 120_000 },
    async ({ signal }) => {
      // A quick 503 keeps each attempt from waiting out its timeout.
      hook.refuse();
      const retained = withStatus(await deliveries(), "pending");
      expect(retained).toHaveLength(LIMIT);
      let attempts = new Map(retained.map((row) => [row.id, row.attempt]));
      for (const round of [1, 2]) {
        const highest = Math.max(...attempts.values());
        // Past the longest wait, still far short of the day attention waits for.
        await clock.advance((WAITS_S[highest - 1] ?? 0) * 1000 + 1000);
        const before = attempts;
        attempts = await pollUntil(
          `attempt round ${String(round)} on every retained delivery`,
          async () => {
            const rows = withStatus(await deliveries(), "pending");
            const further =
              rows.length === LIMIT &&
              rows.every((row) => {
                const was = before.get(row.id);
                return was !== undefined && row.attempt > was;
              });
            return further
              ? new Map(rows.map((row) => [row.id, row.attempt]))
              : undefined;
          },
          signal,
        );
      }
      hook.hold();
      await configure({ webhook_backlog_deliveries: LIMIT });
    },
  );

  // The clock only moves forward, so a second run starts past the day it expects to cross.
  it(
    "lists a webhook in attention once every recorded attempt has failed for a day",
    { retry: 0, timeout: 60_000 },
    async ({ signal }) => {
      for (const id of others) {
        await pollUntil(
          `a failed attempt to ${id}`,
          async () =>
            (await deliveries(id)).some((row) => row.attempt >= 1)
              ? true
              : undefined,
          signal,
        );
      }
      await clock.advance(DAY_MS - 10 * MINUTE_MS);
      expect(await listedInAttention(), "short of a day").toBe(false);
      await clock.advance(20 * MINUTE_MS);
      expect(await listedInAttention(), "past a day").toBe(true);
      for (const id of others) {
        expect(await listedInAttention(id), `${id} past a day`).toBe(true);
      }
    },
  );

  // It repoints, turns off and deletes the webhooks the last case listed, so a second run finds them changed or gone.
  it(
    "clears a listed webhook from attention when it is pointed at another URL, turned off or deleted",
    { retry: 0 },
    async () => {
      const [repointed, turnedOff, deleted] = others as [
        string,
        string,
        string,
      ];
      const moved = await writer().updateWebhook(repointed, {
        url: failing.url("elsewhere"),
      });
      expect(moved.status, JSON.stringify(moved.error)).toBe(200);
      expect(await listedInAttention(repointed), "repointed").toBe(false);
      expect(
        await listedInAttention(turnedOff),
        "before it is turned off",
      ).toBe(true);

      const off = await writer().updateWebhook(turnedOff, { active: false });
      expect(off.status, JSON.stringify(off.error)).toBe(200);
      expect(await listedInAttention(turnedOff), "turned off").toBe(false);
      expect(await listedInAttention(deleted), "before it is deleted").toBe(
        true,
      );

      const gone = await writer().deleteWebhook(deleted);
      expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
      expect(await listedInAttention(deleted), "deleted").toBe(false);
      expect(await listedInAttention(), "the webhook left as it was").toBe(
        true,
      );
    },
  );

  // It drains the backlog once, so a second run finds the earlier successes and a receiver already answering.
  it(
    "drains the backlog once the receiver answers, clears the webhook from attention and queues the next delivery",
    { retry: 0, timeout: 120_000 },
    async ({ signal }) => {
      hook.recover();
      await pollUntil(
        "the backlog to drain",
        async () =>
          withStatus(await deliveries(), "pending").length === 0
            ? true
            : undefined,
        signal,
      );
      expect(withStatus(await deliveries(), "succeeded")).toHaveLength(LIMIT);
      expect(await listedInAttention(), "after a success").toBe(false);
      for (const id of unsent) {
        expect(
          hook.bodies.some((body) => body.includes(id)),
          `${id} was sent`,
        ).toBe(false);
      }

      const earlier = new Set((await deliveries()).map((row) => row.id));
      const sent = await write("after the receiver recovered");
      const next = await pollUntil(
        "the delivery after the backlog drained to be recorded succeeded",
        async () =>
          (await deliveries()).find(
            (row) => !earlier.has(row.id) && row.status === "succeeded",
          ),
        signal,
      );
      expect(next.attempt).toBe(1);
      expect(hook.bodies.some((body) => body.includes(sent))).toBe(true);
      expect(
        (await deliveries()).find((row) => row.status === "pending"),
      ).toBeUndefined();
    },
  );

  // A failed try leaves a delivery held and the byte limit lowered, so a second run finds one pending too many.
  it(
    "records a delivery past a subscription's pending bytes as canceled, with the reason",
    { retry: 0, timeout: 60_000 },
    async ({ signal }) => {
      hook.hold();
      const held = await write(`held ${LARGE}`);
      await pollUntil(
        "the held delivery to reach the receiver",
        async () =>
          hook.bodies.some((sent) => sent.includes(held)) ? true : undefined,
        signal,
      );
      // Each payload fits alone under this limit.
      await configure({ webhook_backlog_bytes: 1.5 * LARGE.length });
      const before = withStatus(await deliveries(), "canceled").length;
      const id = await write(`past ${LARGE}`);
      const canceled = await pollUntil(
        "the delivery past the bytes",
        async () => {
          const rows = withStatus(await deliveries(), "canceled");
          return rows.length > before ? rows : undefined;
        },
        signal,
      );
      expect(canceled).toHaveLength(before + 1);
      for (const row of canceled) {
        expect(row.error).toBe(REASON);
        expect(row.attempt).toBe(0);
      }
      expect(
        withStatus(await deliveries(), "pending"),
        "the held delivery stays pending",
      ).toHaveLength(1);

      hook.recover();
      await configure({ webhook_backlog_bytes: 64 * 1024 * 1024 });
      const sentinel = await write("after the bytes limit rose");
      await pollUntil(
        "the sentinel's delivery",
        async () =>
          hook.bodies.some((sent) => sent.includes(sentinel))
            ? true
            : undefined,
        signal,
      );
      expect(hook.bodies.some((sent) => sent.includes(id))).toBe(false);
    },
  );

  // A failed try leaves the clock moved through the retry schedule and the pending limit lowered.
  it(
    "refuses a redelivery past a subscription's pending limit with 409 backlog_full, keeping the delivery failed",
    { retry: 0, timeout: 120_000 },
    async ({ signal }) => {
      const doomed = await subscribe(failing.url("redelivered"));
      await write("given up on");
      const attempted = (n: number, status: string) =>
        pollUntil(
          `attempt ${String(n)} to be recorded ${status}`,
          async () =>
            (await deliveries(doomed)).find(
              (row) => row.attempt === n && row.status === status,
            ),
          signal,
        );
      for (const [index, wait] of WAITS_S.entries()) {
        await attempted(index + 1, "pending");
        await clock.advance(wait * 1000 + 1000);
      }
      const given = await attempted(8, "failed");
      await write("queued behind it");
      await pollUntil(
        "a second delivery pending",
        async () =>
          withStatus(await deliveries(doomed), "pending").length === 1
            ? true
            : undefined,
        signal,
      );
      await configure({ webhook_backlog_deliveries: 1 });

      const redeliver = () =>
        writer().rawRequest<WebhookDelivery>(
          `/webhooks/${doomed}/deliveries/${given.id}/redeliver`,
          { method: "POST" },
        );
      const refused = await redeliver();
      expect(refused.status).toBe(409);
      expect(refused.error?.error.code).toBe("conflict");
      expect(refused.error?.error.details).toEqual({ reason: "backlog_full" });
      const kept = (await deliveries(doomed)).find(
        (row) => row.id === given.id,
      );
      expect(kept?.status).toBe("failed");
      expect(kept?.attempt).toBe(8);

      await configure({ webhook_backlog_deliveries: 2 });
      const accepted = await redeliver();
      expect(accepted.status, JSON.stringify(accepted.error)).toBe(202);
      expect(accepted.data.status).toBe("pending");
    },
  );
});
