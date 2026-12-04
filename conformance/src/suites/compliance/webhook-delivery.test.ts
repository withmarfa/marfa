import { createServer, type Server } from "node:http";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, WebhookDelivery } from "../../client/types.js";
import {
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
  trackWebhook,
  cleanup,
} from "../../utils/setup.js";
import { createNote, createTask } from "../../generators/items.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { pollUntil, pollWithin } from "../../utils/wait.js";
import {
  expectSignedBy,
  startReceiver,
  type Receiver,
} from "../../utils/webhook-receiver.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let receiver: Receiver;

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "delivers promptly while eight other subscriptions never answer",
  {
    retry: 0,
  },
  async ({ signal }) => {
    let received = 0;
    const stalled = createServer((req) => {
      req.resume();
      received++;
    });
    await new Promise<void>((resolve) =>
      stalled.listen(0, "127.0.0.1", resolve),
    );
    const address = stalled.address();
    if (!address || typeof address === "string")
      throw new Error("no receiver port");
    const ids: string[] = [];
    try {
      for (let i = 0; i < 8; i++) {
        const hook = await client.createWebhook({
          url: `http://127.0.0.1:${address.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        ids.push(hook.data.id);
      }
      const hook = await client.createWebhook({
        url: receiver.hookUrl("unblocked"),
        events: ["item.created"],
      });
      expect(hook.status).toBe(201);
      ids.push(hook.data.id);
      await makeNote("unblocked");
      await pollWithin(
        2_000,
        "healthy delivery beside stalled subscriptions",
        async () => receiver.received.find((r) => r.path === "/hook/unblocked"),
        signal,
      );
      await pollWithin(
        2_000,
        "all stalled receivers to have a request",
        async () => (received === 8 ? true : undefined),
        signal,
      );
      const second = await makeNote("unblocked-again");
      await pollWithin(
        2_000,
        "a second healthy delivery beside stalled subscriptions",
        async () =>
          receiver.received.find(
            (r) => r.path === "/hook/unblocked" && r.body.includes(second),
          ),
        signal,
      );
      expect(received).toBe(8);
    } finally {
      for (const id of ids) await client.deleteWebhook(id);
      stalled.closeAllConnections();
      await new Promise<void>((resolve) => stalled.close(() => resolve()));
    }
  },
);

async function stallingReceiver(): Promise<{
  server: Server;
  port: number;
  received: () => number;
  open: () => number;
}> {
  let received = 0;
  let open = 0;
  const server = createServer((req) => {
    req.resume();
    received++;
  });
  server.on("connection", (socket) => {
    open++;
    socket.on("close", () => {
      open--;
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("no receiver port");
  return {
    server,
    port: address.port,
    received: () => received,
    open: () => open,
  };
}

const reads = { type_permissions: { "*": "read" } };

/** Removes the subscriptions a test made, so none keeps attempting a receiver that is gone. */
async function removeAll(
  made: { id: string; client: MarfaClient }[],
): Promise<void> {
  for (const hook of made) await hook.client.deleteWebhook(hook.id);
}

async function closeStalled(server: Server): Promise<void> {
  server.closeAllConnections();
  await new Promise<void>((resolve) => server.close(() => resolve()));
}

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "delivers promptly to a second maker while one maker's subscriptions never answer",
  {
    retry: 0,
  },
  async ({ signal }) => {
    const stalled = await stallingReceiver();
    const slow = await keyWith("slow-maker", reads);
    const other = await keyWith("other-maker", reads);
    const made: { id: string; client: MarfaClient }[] = [];
    try {
      for (let i = 0; i < 70; i++) {
        const hook = await slow.client.createWebhook({
          url: `http://127.0.0.1:${stalled.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        made.push({ id: hook.data.id, client: slow.client });
      }
      const hook = await other.client.createWebhook({
        url: receiver.hookUrl("other-maker"),
        events: ["item.created"],
      });
      expect(hook.status).toBe(201);
      made.push({ id: hook.data.id, client: other.client });
      await makeNote("other-maker");
      await pollWithin(
        5_000,
        "the second maker's delivery beside a maker whose receiver never answers",
        async () =>
          receiver.received.find((r) => r.path === "/hook/other-maker"),
        signal,
      );
    } finally {
      await removeAll(made);
      await closeStalled(stalled.server);
    }
  },
);

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "starts no ninth attempt of one maker while another maker's delivery is due",
  {
    retry: 0,
  },
  async ({ signal }) => {
    const stalled = await stallingReceiver();
    const alsoStalled = await stallingReceiver();
    const slow = await keyWith("share-slow-maker", reads);
    const other = await keyWith("share-other-maker", reads);
    const made: { id: string; client: MarfaClient }[] = [];
    try {
      for (let i = 0; i < 70; i++) {
        const hook = await slow.client.createWebhook({
          url: `http://127.0.0.1:${stalled.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        made.push({ id: hook.data.id, client: slow.client });
      }
      const hook = await other.client.createWebhook({
        url: `http://127.0.0.1:${alsoStalled.port}/other`,
        events: ["item.created"],
      });
      expect(hook.status).toBe(201);
      made.push({ id: hook.data.id, client: other.client });
      await makeNote("share");
      await pollWithin(
        5_000,
        "the second maker's delivery to be attempted",
        async () => (alsoStalled.received() === 1 ? true : undefined),
        signal,
      );
      await new Promise((resolve) => setTimeout(resolve, 300));
      expect(stalled.received()).toBe(8);
    } finally {
      await removeAll(made);
      await closeStalled(stalled.server);
      await closeStalled(alsoStalled.server);
    }
  },
);

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "lets a maker no other maker waits behind hold more than eight attempts in flight",
  {
    retry: 0,
  },
  async ({ signal }) => {
    const stalled = await stallingReceiver();
    const slow = await keyWith("alone-slow-maker", reads);
    const made: { id: string; client: MarfaClient }[] = [];
    try {
      for (let i = 0; i < 12; i++) {
        const hook = await slow.client.createWebhook({
          url: `http://127.0.0.1:${stalled.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        made.push({ id: hook.data.id, client: slow.client });
      }
      await makeNote("alone");
      await pollWithin(
        5_000,
        "all twelve of the maker's subscriptions to be attempted",
        async () => (stalled.received() === 12 ? true : undefined),
        signal,
      );
    } finally {
      await removeAll(made);
      await closeStalled(stalled.server);
    }
  },
);

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "starts a later maker's delivery at once while one maker holds every attempt it may",
  {
    retry: 0,
  },
  async ({ signal }) => {
    const stalled = await stallingReceiver();
    const slow = await keyWith("later-slow-maker", reads);
    const later = await keyWith("later-other-maker", reads);
    const made: { id: string; client: MarfaClient }[] = [];
    try {
      for (let i = 0; i < 70; i++) {
        const hook = await slow.client.createWebhook({
          url: `http://127.0.0.1:${stalled.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        made.push({ id: hook.data.id, client: slow.client });
      }
      await makeNote("later-first");
      await pollWithin(
        5_000,
        "the first maker to hold the attempts it may",
        async () => (stalled.received() >= 56 ? true : undefined),
        signal,
      );
      const hook = await later.client.createWebhook({
        url: receiver.hookUrl("later-maker"),
        events: ["item.created"],
      });
      expect(hook.status).toBe(201);
      made.push({ id: hook.data.id, client: later.client });
      await makeNote("later-second");
      await pollWithin(
        5_000,
        "the later maker's delivery beside a maker holding the attempts it may",
        async () =>
          receiver.received.find((r) => r.path === "/hook/later-maker"),
        signal,
      );
      expect(stalled.received()).toBe(56);
    } finally {
      await removeAll(made);
      await closeStalled(stalled.server);
    }
  },
);

// The claim is a delivery time bound, and the retry would find the first run's deliveries at the shared receiver.
it(
  "starts a third maker's delivery only when an attempt ends once two makers hold every attempt",
  {
    retry: 0,
  },
  async ({ signal }) => {
    const first = await stallingReceiver();
    const second = await stallingReceiver();
    const firstMaker = await keyWith("third-first-maker", reads);
    const secondMaker = await keyWith("third-second-maker", reads);
    const thirdMaker = await keyWith("third-third-maker", reads);
    const made: { id: string; client: MarfaClient }[] = [];
    const secondMade: { id: string; client: MarfaClient }[] = [];
    try {
      for (let i = 0; i < 70; i++) {
        const hook = await firstMaker.client.createWebhook({
          url: `http://127.0.0.1:${first.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        made.push({ id: hook.data.id, client: firstMaker.client });
      }
      await makeNote("third-first");
      await pollWithin(
        5_000,
        "the first maker to hold the attempts it may",
        async () => (first.received() >= 56 ? true : undefined),
        signal,
      );
      for (let i = 0; i < 8; i++) {
        const hook = await secondMaker.client.createWebhook({
          url: `http://127.0.0.1:${second.port}/${i}`,
          events: ["item.created"],
        });
        expect(hook.status).toBe(201);
        secondMade.push({ id: hook.data.id, client: secondMaker.client });
      }
      await makeNote("third-second");
      await pollWithin(
        5_000,
        "the second maker to hold the attempts left over",
        async () => (second.received() === 8 ? true : undefined),
        signal,
      );
      const hook = await thirdMaker.client.createWebhook({
        url: receiver.hookUrl("third-maker"),
        events: ["item.created"],
      });
      expect(hook.status).toBe(201);
      made.push({ id: hook.data.id, client: thirdMaker.client });
      await makeNote("third-third");
      await new Promise((resolve) => setTimeout(resolve, 500));
      expect(
        receiver.received.some((r) => r.path === "/hook/third-maker"),
      ).toBe(false);
      expect(first.received()).toBe(56);
      // Removed first, so the second maker's later deliveries do not take the freed attempts.
      await removeAll(secondMade);
      secondMade.length = 0;
      expect(
        receiver.received.some((r) => r.path === "/hook/third-maker"),
      ).toBe(false);
      expect(first.open()).toBe(56);
      expect(second.open()).toBe(8);
      second.server.closeAllConnections();
      await pollWithin(
        5_000,
        "the third maker's delivery once the second maker's attempts end",
        async () =>
          receiver.received.find((r) => r.path === "/hook/third-maker"),
        signal,
      );
      expect(first.received()).toBe(56);
    } finally {
      await removeAll(made);
      await removeAll(secondMade);
      await closeStalled(first.server);
      await closeStalled(second.server);
    }
  },
);

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "webhook-delivery",
  ));
  receiver = await startReceiver();
});

afterAll(async () => {
  await cleanup(ctx);
  await receiver.close();
});

async function keyWith(
  label: string,
  reach: Record<string, unknown>,
): Promise<{ id: string; client: MarfaClient }> {
  const minted = await client.createKey({
    label,
    source: `${ctx.source}-${label}`,
    permissions: ["webhooks.manage"],
    ...reach,
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return {
    id: minted.data.id,
    client: new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key }),
  };
}

async function registerEdgeType(label: string): Promise<string> {
  const id = `mock.webhook.${label}.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    label: "Test edge type",
    id,
    cardinality: "many-to-many",
  });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  trackEdgeType(ctx, id);
  return id;
}

async function makeNote(label: string): Promise<string> {
  const note = await client.createItem(
    createNote({ source: ctx.source, properties: { body: `hook-${label}` } }),
  );
  expect(note.ok, JSON.stringify(note.error)).toBe(true);
  trackItem(ctx, note.data.item.id);
  return note.data.item.id;
}

async function makeTask(label: string): Promise<string> {
  const task = await client.createItem(
    createTask({ source: ctx.source, properties: { title: `hook-${label}` } }),
  );
  expect(task.ok, JSON.stringify(task.error)).toBe(true);
  trackItem(ctx, task.data.item.id);
  return task.data.item.id;
}

async function link(
  source: string,
  target: string,
  edgeType: string,
): Promise<string> {
  const edge = await client.createEdge({
    from_id: source,
    to_id: target,
    edge_type: edgeType,
  });
  expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
  trackEdge(ctx, edge.data.edge.id);
  return edge.data.edge.id;
}

interface Attempt {
  at: number;
  method: string;
  headers: Record<string, string | string[] | undefined>;
  body: string;
}

interface Answer {
  status: number;
  headers?: Record<string, string>;
}

interface ScriptedReceiver {
  url: string;
  hookUrl: (label: string) => string;
  attempts: (label: string) => Attempt[];
  /**
   * The subscriptions made on this receiver. `close` deletes them first: a
   * subscription left active after its receiver is gone queues a failing
   * delivery for every later note, and a backlog of them delays a fresh one.
   */
  webhooks: { id: string; owner: MarfaClient }[];
  close: () => Promise<void>;
}

async function startScriptedReceiver(
  answer: (label: string, attempt: number) => Answer,
): Promise<ScriptedReceiver> {
  const byLabel = new Map<string, Attempt[]>();
  const webhooks: ScriptedReceiver["webhooks"] = [];
  const server: Server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk: Buffer) => {
      body += chunk.toString("utf8");
    });
    req.on("end", () => {
      const label = (req.url ?? "").replace(/^\/hook\//, "");
      const seen = byLabel.get(label) ?? [];
      seen.push({
        at: Date.now(),
        method: req.method ?? "",
        headers: req.headers,
        body,
      });
      byLabel.set(label, seen);
      const { status, headers } = answer(label, seen.length);
      res.writeHead(status, headers);
      res.end("ok");
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the receiver did not bind to a port");
  }
  const url = `http://127.0.0.1:${String(address.port)}/hook`;
  return {
    url,
    hookUrl: (label) => `${url}/${label}`,
    attempts: (label) => byLabel.get(label) ?? [],
    webhooks,
    close: async () => {
      for (const { id, owner } of webhooks) await owner.deleteWebhook(id);
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

async function subscribe(
  hook: ScriptedReceiver,
  label: string,
  owner: MarfaClient = client,
  events: string[] = ["item.created"],
): Promise<{ id: string; secret: string }> {
  const created = await owner.createWebhook({
    url: hook.hookUrl(label),
    events,
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  trackWebhook(ctx, created.data.id, owner);
  hook.webhooks.push({ id: created.data.id, owner });
  return { id: created.data.id, secret: created.data.secret };
}

async function deliveryOf(
  webhookId: string,
  settled: (row: WebhookDelivery) => boolean,
  signal: AbortSignal,
  owner: MarfaClient = client,
): Promise<WebhookDelivery> {
  return pollUntil(
    `the delivery of ${webhookId} to settle`,
    async () => {
      const rows = await owner.listWebhookDeliveries(webhookId);
      expect(rows.ok).toBe(true);
      const row = rows.data.data[0];
      return row !== undefined && settled(row) ? row : undefined;
    },
    signal,
  );
}

async function waitForRetries(
  done: () => boolean,
  what: string,
  signal: AbortSignal,
) {
  await pollUntil(what, async () => (done() ? true : undefined), signal);
}

const signedAt = (attempt: Attempt): number =>
  Number(/^t=(\d+),/.exec(String(attempt.headers["x-marfa-signature"]))?.[1]);

async function purge(itemId: string): Promise<void> {
  expect((await client.deleteItem(itemId)).ok).toBe(true);
  const purged = await client.purgeItem(itemId);
  expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
}

describe("outbound webhook delivery", () => {
  it("sends no edge.deleted for an edge a purge took to an owner who may not read the purged item's type, and sends it for a type the owner reads", async ({
    signal,
  }) => {
    const edgeType = await registerEdgeType("purged-source");
    const owner = await keyWith("purged-source-owner", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrow = await owner.client.createWebhook({
      url: receiver.hookUrl("purged-narrow"),
      events: ["edge.deleted"],
    });
    expect(narrow.status).toBe(201);
    trackWebhook(ctx, narrow.data.id, owner.client);
    // The witness that the purge announced the edge and it could be sent:
    // a subscription of the run's own key, which reads every type.
    const wide = await client.createWebhook({
      url: receiver.hookUrl("purged-wide"),
      events: ["edge.deleted"],
    });
    expect(wide.status).toBe(201);
    trackWebhook(ctx, wide.data.id, client);

    const target = await makeNote("purged-target");
    const task = await makeTask("purged-source");
    const taskEdge = await link(task, target, edgeType);
    await purge(task);

    // The sentinel: the same purge of a source the owner reads, written
    // after the first so its delivery says the first was already decided.
    const note = await makeNote("purged-readable-source");
    const noteEdge = await link(note, target, edgeType);
    await purge(note);

    const delivered = await receiver.waitFor(
      (r) => r.path === "/hook/purged-narrow" && r.body.includes(noteEdge),
      signal,
    );
    expect(delivered.headers["x-marfa-event-type"]).toBe("edge.deleted");
    expect(JSON.parse(delivered.body)).toMatchObject({
      event_type: "edge.deleted",
      from_type: "core.note",
      purged_with: note,
    });
    await receiver.waitFor(
      (r) => r.path === "/hook/purged-wide" && r.body.includes(taskEdge),
      signal,
    );
    await receiver.waitFor(
      (r) => r.path === "/hook/purged-wide" && r.body.includes(noteEdge),
      signal,
    );

    expect(
      receiver.received.filter(
        (r) => r.path === "/hook/purged-narrow" && r.body.includes(taskEdge),
      ),
      "an owner that may not read tasks was sent the edge of a purged task",
    ).toHaveLength(0);
    const rows = await owner.client.listWebhookDeliveries(narrow.data.id);
    expect(rows.ok).toBe(true);
    expect(rows.data.data).toHaveLength(1);
  });
  it("leaves a delivery pending after a 500 and retries it with the same ids", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((_, n) => ({
      status: n === 1 ? 500 : 200,
    }));
    try {
      const sub = await subscribe(hook, "retried");
      const note = await makeNote("retried");
      await pollUntil(
        "the first attempt",
        async () => (hook.attempts("retried").length >= 1 ? true : undefined),
        signal,
      );

      const failed = await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
      expect(failed).toMatchObject({
        status: "pending",
        succeeded: false,
        status_code: 500,
        error: "HTTP 500",
        attempt: 1,
      });

      await waitForRetries(
        () => hook.attempts("retried").length >= 2,
        "the retry",
        signal,
      );
      const [first, second] = hook.attempts("retried");
      for (const attempt of [first, second]) {
        expectSignedBy({ ...attempt, path: "" }, sub.secret);
        expect(attempt.body).toContain(note);
      }
      const a = JSON.parse(first!.body) as {
        event_id: string;
        delivery_id: string;
        delivered_at: string;
      };
      const b = JSON.parse(second!.body) as typeof a;
      expect(b.delivery_id).toBe(a.delivery_id);
      expect(b.delivery_id).toBe(failed.id);
      expect(b.event_id).toBe(a.event_id);
      expect(Number.isNaN(Date.parse(b.delivered_at))).toBe(false);
      expect(b.delivered_at).not.toBe(a.delivered_at);
      expect(signedAt(second!)).toBeGreaterThan(signedAt(first!));

      const settled = await deliveryOf(
        sub.id,
        (r) => r.status === "succeeded",
        signal,
      );
      expect(settled).toMatchObject({
        id: failed.id,
        succeeded: true,
        status_code: 200,
        attempt: 2,
      });
    } finally {
      await hook.close();
    }
  });

  it("waits for the Retry-After a receiver names, and never less than the ordinary wait", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((_, n) => {
      if (n === 1) return { status: 503, headers: { "Retry-After": "4" } };
      if (n === 2) return { status: 503, headers: { "Retry-After": "1" } };
      return { status: 200 };
    });
    try {
      const sub = await subscribe(hook, "retry-after");
      await makeNote("retry-after");
      await waitForRetries(
        () => hook.attempts("retry-after").length >= 3,
        "the third attempt",
        signal,
      );
      const [first, second, third] = hook.attempts("retry-after") as [
        Attempt,
        Attempt,
        Attempt,
      ];
      // The receiver stamps an arrival after the server chose the wait, so a
      // wait honored in full shows as at least its length between arrivals.
      expect(
        second.at - first.at,
        "a hint above the ordinary wait",
      ).toBeGreaterThanOrEqual(4000);
      expect(
        third.at - second.at,
        "a hint below the ordinary wait",
      ).toBeGreaterThanOrEqual(5000);
      const settled = await deliveryOf(
        sub.id,
        (r) => r.status === "succeeded",
        signal,
      );
      expect(settled.attempt).toBe(3);
    } finally {
      await hook.close();
    }
  });

  it("retries a 408 and a 429, and gives up at once on any other 4xx answer", async ({
    signal,
  }) => {
    const permanent = [400, 404, 410, 422];
    const hook = await startScriptedReceiver((label, n) => {
      if (label === "408" || label === "429") {
        return { status: n === 1 ? Number(label) : 200 };
      }
      return { status: Number(label) };
    });
    try {
      const subs = new Map<string, { id: string }>();
      for (const label of ["408", "429", ...permanent.map(String)]) {
        subs.set(label, await subscribe(hook, label));
      }
      await makeNote("statuses");

      for (const [label, sub] of subs) {
        const row = await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
        const retried = label === "408" || label === "429";
        expect(row, label).toMatchObject({
          status: retried ? "pending" : "failed",
          succeeded: false,
          status_code: Number(label),
          error: `HTTP ${label}`,
          attempt: 1,
        });
      }

      // The retried two are attempted again, and the run that does so would
      // have picked up any other delivery still pending.
      await waitForRetries(
        () =>
          hook.attempts("408").length >= 2 && hook.attempts("429").length >= 2,
        "the retries of the 408 and the 429",
        signal,
      );
      for (const label of ["408", "429"]) {
        const row = await deliveryOf(
          subs.get(label)!.id,
          (r) => r.status === "succeeded",
          signal,
        );
        expect(row, label).toMatchObject({ status_code: 200, attempt: 2 });
      }
      for (const label of permanent.map(String)) {
        expect(hook.attempts(label), label).toHaveLength(1);
      }
    } finally {
      await hook.close();
    }
  });

  it("gives up on a redirect without following it", async ({ signal }) => {
    const statuses = [301, 302, 303, 307, 308];
    const target = "redirect-target";
    const hook = await startScriptedReceiver((label) => {
      const status = Number(/^redirect-(\d+)$/.exec(label)?.[1]);
      return statuses.includes(status)
        ? { status, headers: { Location: `${hook.hookUrl(target)}` } }
        : { status: 200 };
    });
    try {
      const subs = new Map<number, { id: string }>();
      for (const status of statuses) {
        subs.set(status, await subscribe(hook, `redirect-${String(status)}`));
      }
      await makeNote("redirects");

      for (const [status, sub] of subs) {
        const row = await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
        expect(row, String(status)).toMatchObject({
          status: "failed",
          status_code: status,
          error:
            "The receiver answered with a redirect, which is not followed.",
          attempt: 1,
        });
        expect(hook.attempts(`redirect-${String(status)}`)).toHaveLength(1);
      }
      expect(hook.attempts(target), "a redirect was followed").toHaveLength(0);

      // The witness: the target is a place the receiver records a visit to.
      expect(
        (await fetch(hook.hookUrl(target), { method: "POST" })).status,
      ).toBe(200);
      expect(hook.attempts(target)).toHaveLength(1);
    } finally {
      await hook.close();
    }
  });

  it("settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((label, n) => ({
      status:
        label === "replacement" || (label === "control" && n > 1) ? 200 : 500,
    }));
    try {
      const subs = new Map<string, { id: string }>();
      for (const label of ["repointed", "off", "deleted", "control"]) {
        subs.set(label, await subscribe(hook, label));
      }
      await makeNote("settled-unsent");
      for (const [label, sub] of subs) {
        const row = await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
        expect(row, label).toMatchObject({
          status: "pending",
          status_code: 500,
        });
      }

      const repoint = await client.updateWebhook(subs.get("repointed")!.id, {
        url: hook.hookUrl("replacement"),
      });
      expect(repoint.ok).toBe(true);
      const off = await client.updateWebhook(subs.get("off")!.id, {
        active: false,
      });
      expect(off.ok).toBe(true);
      expect((await client.deleteWebhook(subs.get("deleted")!.id)).ok).toBe(
        true,
      );

      // Past the wait that made each of them due, with the run that retries
      // the untouched subscription a witness that a due delivery is attempted.
      const lastFirst = Math.max(
        ...["repointed", "off", "deleted", "control"].map(
          (label) => hook.attempts(label)[0]!.at,
        ),
      );
      await waitForRetries(
        () =>
          hook.attempts("control").length >= 2 &&
          Date.now() >= lastFirst + 1500,
        "the retry of the untouched subscription",
        signal,
      );

      for (const [label, reason] of [
        ["repointed", "The subscription was pointed at another URL."],
        ["off", "The subscription was turned off."],
      ] as const) {
        const row = await deliveryOf(subs.get(label)!.id, () => true, signal);
        expect(row, label).toMatchObject({
          status: "canceled",
          succeeded: false,
          error: reason,
          status_code: 500,
          attempt: 1,
        });
      }
      const gone = await client.listWebhookDeliveries(subs.get("deleted")!.id);
      expect(gone.status).toBe(404);
      expect(gone.error?.error.code).toBe("webhook_not_found");
      for (const label of ["repointed", "off", "deleted"]) {
        expect(hook.attempts(label), `${label} was sent to again`).toHaveLength(
          1,
        );
      }
      expect(hook.attempts("replacement")).toHaveLength(0);
    } finally {
      await hook.close();
    }
  });

  it("settles a pending delivery unsent when its events or type_filter no longer select it, and sends one they select at the attempt", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((_, n) => ({
      status: n === 1 ? 500 : 200,
    }));
    const reason =
      "The subscription's events or type filter no longer select this event.";
    try {
      const subs = new Map<string, { id: string }>();
      const create = async (
        label: string,
        events: string[],
        typeFilter?: string,
      ) => {
        const created = await client.createWebhook({
          url: hook.hookUrl(label),
          events,
          ...(typeFilter !== undefined && { type_filter: typeFilter }),
        });
        expect(created.status, JSON.stringify(created.error)).toBe(201);
        trackWebhook(ctx, created.data.id, client);
        hook.webhooks.push({ id: created.data.id, owner: client });
        return created.data;
      };
      const both = ["item.created", "item.trashed"];
      subs.set("events-narrowed", await create("events-narrowed", both));
      subs.set(
        "type-narrowed",
        await create("type-narrowed", ["item.created"], "core.note"),
      );
      subs.set("unrelated", await create("unrelated", both, "core.note"));
      subs.set(
        "events-widened-again",
        await create("events-widened-again", both),
      );
      subs.set(
        "type-widened-again",
        await create("type-widened-again", ["item.created"], "core.note"),
      );
      subs.set("control", await create("control", both));
      const earlier = await makeNote("filters-narrowed");
      for (const [label, sub] of subs) {
        expect(
          await deliveryOf(sub.id, (r) => r.attempt === 1, signal),
          label,
        ).toMatchObject({ status: "pending", status_code: 500 });
      }

      const patch = async (
        label: string,
        changes: Parameters<MarfaClient["updateWebhook"]>[1],
      ) => {
        const updated = await client.updateWebhook(
          subs.get(label)!.id,
          changes,
        );
        expect(updated.ok, `${label}: ${JSON.stringify(updated.error)}`).toBe(
          true,
        );
      };
      await patch("events-narrowed", { events: ["item.trashed"] });
      await patch("type-narrowed", { type_filter: "core.task" });
      await patch("unrelated", { active: true });
      await patch("events-widened-again", { events: ["item.trashed"] });
      await patch("events-widened-again", { events: both });
      await patch("type-widened-again", { type_filter: "core.task" });
      await patch("type-widened-again", { type_filter: "core.note" });

      // Settled by the PATCH itself, before any retry has run, and not
      // revived by widening the field again.
      for (const label of [
        "events-narrowed",
        "type-narrowed",
        "events-widened-again",
        "type-widened-again",
      ]) {
        const rows = await client.listWebhookDeliveries(subs.get(label)!.id);
        expect(rows.data.data, label).toHaveLength(1);
        expect(rows.data.data[0], label).toMatchObject({
          status: "canceled",
          error: reason,
          attempt: 1,
        });
      }

      // Every subscription's retry is due once the last first attempt is
      // 1.5 seconds old, and each still selecting the event is retried then,
      // so waiting for both, not the control alone, leaves none unsent.
      const lastFirst = Math.max(
        ...[...subs.keys()].map((label) => hook.attempts(label)[0]!.at),
      );
      await waitForRetries(
        () =>
          Date.now() >= lastFirst + 1500 &&
          ["unrelated", "control"].every(
            (label) => hook.attempts(label).length >= 2,
          ),
        "the retry of every subscription that still selects the event",
        signal,
      );

      for (const label of [
        "events-narrowed",
        "type-narrowed",
        "events-widened-again",
        "type-widened-again",
      ]) {
        expect(
          await deliveryOf(subs.get(label)!.id, () => true, signal),
          label,
        ).toMatchObject({
          status: "canceled",
          succeeded: false,
          error: reason,
          status_code: 500,
          attempt: 1,
        });
        expect(hook.attempts(label), `${label} was sent to again`).toHaveLength(
          1,
        );
      }
      for (const label of ["unrelated", "control"]) {
        expect(
          await deliveryOf(
            subs.get(label)!.id,
            (r) => r.status === "succeeded",
            signal,
          ),
          label,
        ).toMatchObject({ attempt: 2, error: null });
        expect(hook.attempts(label), label).toHaveLength(2);
      }

      // Widening again revives nothing: the settled delivery stays settled,
      // and only an event written after the change is sent.
      await patch("events-narrowed", { events: both });
      await patch("type-narrowed", { type_filter: null });
      const later = await makeNote("filters-widened");
      for (const label of ["events-narrowed", "type-narrowed"]) {
        // The receiver sees the request before the server records its outcome.
        const rows = await pollUntil(
          `the recorded delivery of ${label} for a later event`,
          async () => {
            if (hook.attempts(label).length < 2) return undefined;
            const listed = await client.listWebhookDeliveries(
              subs.get(label)!.id,
            );
            return listed.data.data.some((r) => r.status === "pending")
              ? undefined
              : listed;
          },
          signal,
        );
        expect(rows.data.data, label).toHaveLength(2);
        expect(rows.data.data.map((r) => r.status).sort(), label).toEqual([
          "canceled",
          "succeeded",
        ]);
        const bodies = hook
          .attempts(label)
          .map((a) => (JSON.parse(a.body) as { item: { id: string } }).item.id);
        expect(bodies, label).toEqual([earlier, later]);
      }
    } finally {
      await hook.close();
    }
  });

  it("refuses to redeliver a delivery that is pending, delivered or canceled with 409 conflict, where a failed one is accepted", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((label) => ({
      status: label === "delivered" ? 200 : label === "failed" ? 400 : 500,
    }));
    try {
      const subs = new Map<string, { id: string }>();
      for (const label of ["pending", "delivered", "canceled", "failed"]) {
        subs.set(label, await subscribe(hook, label));
      }
      await makeNote("redeliver-states");
      const rows = new Map<string, WebhookDelivery>();
      for (const [label, sub] of subs) {
        rows.set(
          label,
          await deliveryOf(sub.id, (r) => r.attempt === 1, signal),
        );
      }
      expect(rows.get("pending")?.status).toBe("pending");
      expect(rows.get("delivered")?.status).toBe("succeeded");
      expect(rows.get("failed")?.status).toBe("failed");
      const repoint = await client.updateWebhook(subs.get("canceled")!.id, {
        url: hook.hookUrl("canceled-elsewhere"),
      });
      expect(repoint.ok).toBe(true);
      rows.set(
        "canceled",
        await deliveryOf(
          subs.get("canceled")!.id,
          (r) => r.status === "canceled",
          signal,
        ),
      );

      const redeliver = (label: string) =>
        client.rawRequest<WebhookDelivery>(
          `/webhooks/${subs.get(label)!.id}/deliveries/${rows.get(label)!.id}/redeliver`,
          { method: "POST" },
        );
      for (const label of ["pending", "delivered", "canceled"]) {
        const refused = await redeliver(label);
        expect(refused.status, label).toBe(409);
        expect(refused.error?.error.code, label).toBe("conflict");
        expect(refused.error?.error.details, label).toEqual({
          reason: "delivery_not_failed",
        });
        const audit = await client.listAudit({
          action: "webhook.delivery.redeliver",
          resource_id: rows.get(label)!.id,
        });
        expect(audit.data.data, label).toHaveLength(0);
        expect(
          (await client.listWebhookDeliveries(subs.get(label)!.id)).data
            .data[0],
          label,
        ).toMatchObject({
          status: rows.get(label)!.status,
          attempt: rows.get(label)!.attempt,
        });
      }

      // The witness: the same door accepts a delivery that failed for good.
      const accepted = await redeliver("failed");
      expect(accepted.status).toBe(202);
      expect(accepted.data.status).toBe("pending");
    } finally {
      await hook.close();
    }
  });

  it("clears the error a failed attempt recorded when a later attempt succeeds", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver((_, n) => ({
      status: n === 1 ? 503 : 200,
    }));
    try {
      const sub = await subscribe(hook, "cleared");
      await makeNote("cleared");
      const failed = await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
      expect(failed).toMatchObject({
        status: "pending",
        status_code: 503,
        error: "HTTP 503",
      });

      await waitForRetries(
        () => hook.attempts("cleared").length >= 2,
        "the retry",
        signal,
      );
      const settled = await deliveryOf(
        sub.id,
        (r) => r.status === "succeeded",
        signal,
      );
      expect(settled).toMatchObject({
        id: failed.id,
        status_code: 200,
        attempt: 2,
        error: null,
      });
    } finally {
      await hook.close();
    }
  });

  it("narrows what a retry carries to the credential as it stands after the event", async ({
    signal,
  }) => {
    const owner = await keyWith("narrowed-extensions", {
      type_permissions: { "*": "read" },
      extension_permissions: { "webhook.keep": "read", "webhook.drop": "read" },
    });
    let refuse = true;
    const hook = await startScriptedReceiver(() => ({
      status: refuse ? 500 : 200,
    }));
    try {
      // The first namespace is written before the subscription, so the one
      // event it is sent holds both namespaces.
      const note = await makeNote("narrowed-extensions");
      expect(
        (await client.setItemExtension(note, "webhook.keep", { a: 1 })).ok,
      ).toBe(true);
      const sub = await subscribe(hook, "narrowed", owner.client, [
        "metadata.changed",
      ]);
      expect(
        (await client.setItemExtension(note, "webhook.drop", { b: 2 })).ok,
      ).toBe(true);
      await pollUntil(
        "the first attempt",
        async () => (hook.attempts("narrowed").length >= 1 ? true : undefined),
        signal,
      );
      const namespacesOf = (attempt: Attempt): string[] =>
        Object.keys(
          (JSON.parse(attempt.body) as { metadata: { extensions: object } })
            .metadata.extensions,
        ).sort();
      const [first] = hook.attempts("narrowed") as [Attempt];
      // The witness: before the narrowing the event carried both.
      expect(namespacesOf(first)).toEqual(["webhook.drop", "webhook.keep"]);
      await deliveryOf(sub.id, (r) => r.attempt === 1, signal, owner.client);

      const narrowed = await client.updateKey(owner.id, {
        extension_permissions: { "webhook.keep": "read" },
      });
      expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
      refuse = false;
      await waitForRetries(
        () => hook.attempts("narrowed").length >= 2,
        "the retry",
        signal,
      );
      const [, retry] = hook.attempts("narrowed") as [Attempt, Attempt];
      expect(namespacesOf(retry)).toEqual(["webhook.keep"]);
      const ids = [first, retry].map(
        (a) => (JSON.parse(a.body) as { delivery_id: string }).delivery_id,
      );
      expect(ids[1]).toBe(ids[0]);
      const settled = await deliveryOf(
        sub.id,
        (r) => r.status === "succeeded",
        signal,
        owner.client,
      );
      expect(settled.id).toBe(ids[0]);
    } finally {
      await hook.close();
    }
  });

  it("settles a pending delivery unsent when the credential is narrowed away from its type", async ({
    signal,
  }) => {
    const owner = await keyWith("narrowed-types", {
      type_permissions: { "core.note": "read", "core.task": "read" },
    });
    const hook = await startScriptedReceiver((label, n) => ({
      status: label === "control" && n > 1 ? 200 : 500,
    }));
    try {
      const narrowed = await subscribe(hook, "narrowed-away", owner.client);
      const control = await subscribe(hook, "control");
      await makeTask("narrowed-away");
      const pending = await deliveryOf(
        narrowed.id,
        (r) => r.attempt === 1,
        signal,
        owner.client,
      );
      await deliveryOf(control.id, (r) => r.attempt === 1, signal);
      expect(pending).toMatchObject({ status: "pending", status_code: 500 });

      const update = await client.updateKey(owner.id, {
        type_permissions: { "core.note": "read" },
      });
      expect(update.ok, JSON.stringify(update.error)).toBe(true);
      const lastFirst = Math.max(
        hook.attempts("narrowed-away")[0]!.at,
        hook.attempts("control")[0]!.at,
      );
      await waitForRetries(
        () =>
          hook.attempts("control").length >= 2 &&
          Date.now() >= lastFirst + 1500,
        "the retry of the control subscription",
        signal,
      );

      const row = await deliveryOf(
        narrowed.id,
        () => true,
        signal,
        owner.client,
      );
      expect(row).toMatchObject({
        id: pending.id,
        status: "canceled",
        succeeded: false,
        error:
          "The credential the subscription belongs to may not read this event.",
        status_code: 500,
        attempt: 1,
      });
      expect(hook.attempts("narrowed-away")).toHaveLength(1);
    } finally {
      await hook.close();
    }
  });

  it("delivers the marks of a stream frame, naming another item only to an owner who may read its type", async ({
    signal,
  }) => {
    const owner = await keyWith("marks-notes-owner", {
      type_permissions: { "core.note": "read" },
    });
    const events = ["item.trashed", "item.restored", "item.purged"];
    const full = await client.createWebhook({
      url: receiver.hookUrl("marks-full"),
      events,
    });
    const notes = await owner.client.createWebhook({
      url: receiver.hookUrl("marks-notes"),
      events,
    });
    expect(full.status).toBe(201);
    expect(notes.status).toBe(201);
    trackWebhook(ctx, full.data.id, client);
    trackWebhook(ctx, notes.data.id, owner.client);

    const root = await makeTask("marks-root");
    const child = await makeNote("marks-child");
    const alone = await makeNote("marks-alone");
    const edgeType = "parent-of";
    await link(root, child, edgeType);
    expect((await client.deleteItem(root)).ok).toBe(true);
    expect((await client.restoreItem(root)).ok).toBe(true);
    expect((await client.deleteItem(root)).ok).toBe(true);
    expect((await client.purgeItem(child)).ok).toBe(true);
    // The sentinel for the notes owner: written after everything above.
    expect((await client.deleteItem(alone)).ok).toBe(true);

    type Marked = { id: string } & Record<string, unknown>;
    const framesAt = (label: string, eventType: string, id: string): Marked[] =>
      receiver.received
        .filter(
          (r) =>
            r.path === `/hook/${label}` &&
            r.headers["x-marfa-event-type"] === eventType &&
            (JSON.parse(r.body) as { item: Marked }).item.id === id,
        )
        .map((r) => (JSON.parse(r.body) as { item: Marked }).item);
    const restoredWith = (label: string, id: string): unknown[] =>
      receiver.received
        .filter(
          (r) =>
            r.path === `/hook/${label}` &&
            r.headers["x-marfa-event-type"] === "item.restored" &&
            (JSON.parse(r.body) as { item: Marked }).item.id === id,
        )
        .map(
          (r) =>
            (JSON.parse(r.body) as { restored_with?: string }).restored_with,
        );

    // Each delivery is its own request, so the sentinel arriving does not say
    // the earlier ones have; each is waited for by what it must carry.
    for (const label of ["marks-full", "marks-notes"]) {
      await pollUntil(
        `the deliveries to ${label}`,
        async () =>
          framesAt(label, "item.trashed", child).length >= 2 &&
          framesAt(label, "item.trashed", alone).length >= 1 &&
          framesAt(label, "item.purged", child).length >= 1 &&
          restoredWith(label, child).length >= 1
            ? true
            : undefined,
        signal,
      );
    }

    for (const eventType of ["item.trashed", "item.purged"]) {
      const frames = framesAt("marks-full", eventType, child);
      expect(frames.length, eventType).toBeGreaterThan(0);
      for (const item of frames) {
        expect(item.trashed_by_cascade, eventType).toBe(true);
        expect(item.trashed_with, eventType).toBe(root);
      }
    }
    expect(restoredWith("marks-full", child)).toEqual([root]);
    expect(restoredWith("marks-full", root)).toEqual([undefined]);

    for (const eventType of ["item.trashed", "item.purged"]) {
      const frames = framesAt("marks-notes", eventType, child);
      expect(frames.length, eventType).toBeGreaterThan(0);
      for (const item of frames) {
        expect(item.trashed_by_cascade, eventType).toBe(true);
        expect(item, eventType).not.toHaveProperty("trashed_with");
      }
    }
    expect(restoredWith("marks-notes", child)).toEqual([undefined]);
    for (const eventType of events) {
      expect(framesAt("marks-notes", eventType, root), eventType).toHaveLength(
        0,
      );
    }
  });

  it("answers a redelivery on a subscription another credential registered 404 webhook_not_found, and accepts the owner's", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver(() => ({ status: 400 }));
    try {
      const sub = await subscribe(hook, "foreign-redeliver");
      await makeNote("foreign-redeliver");
      const failed = await deliveryOf(
        sub.id,
        (r) => r.status === "failed",
        signal,
      );
      const other = await keyWith("foreign-redeliverer", {});
      const path = `/webhooks/${sub.id}/deliveries/${failed.id}/redeliver`;

      for (const refused of [
        await other.client.rawRequest(path, { method: "POST" }),
        await other.client.rawRequest(
          `/webhooks/${sub.id}-unknown/deliveries/${failed.id}/redeliver`,
          { method: "POST" },
        ),
      ]) {
        expect(refused.status).toBe(404);
        expect(refused.error?.error.code).toBe("webhook_not_found");
      }
      const audit = await client.listAudit({
        action: "webhook.delivery.redeliver",
        resource_id: failed.id,
      });
      expect(audit.data.data).toHaveLength(0);
      expect((await deliveryOf(sub.id, () => true, signal)).status).toBe(
        "failed",
      );

      const accepted = await client.rawRequest<WebhookDelivery>(path, {
        method: "POST",
      });
      expect(accepted.status).toBe(202);
    } finally {
      await hook.close();
    }
  });

  it("queues one transition when a redelivery is requested twice at once, and records one audit entry", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver(() => ({ status: 400 }));
    try {
      const sub = await subscribe(hook, "twice");
      await makeNote("twice");
      const failed = await deliveryOf(
        sub.id,
        (r) => r.status === "failed",
        signal,
      );
      const path = `/webhooks/${sub.id}/deliveries/${failed.id}/redeliver`;

      const answers = await Promise.all([
        client.rawRequest<WebhookDelivery>(path, { method: "POST" }),
        client.rawRequest<WebhookDelivery>(path, { method: "POST" }),
      ]);
      expect(answers.map((a) => a.status).sort()).toEqual([202, 409]);
      const refused = answers.find((a) => a.status === 409);
      expect(refused?.error?.error.code).toBe("conflict");
      const audit = await client.listAudit({
        action: "webhook.delivery.redeliver",
        resource_id: failed.id,
      });
      expect(audit.data.data).toHaveLength(1);
    } finally {
      await hook.close();
    }
  });

  it("sends a subscription no event written before it was registered", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver(() => ({ status: 200 }));
    try {
      const before: string[] = [];
      for (let i = 0; i < 10; i++)
        before.push(await makeNote(`before-${String(i)}`));
      const sub = await subscribe(hook, "after-registration");
      const after = await makeNote("after-registration");
      await pollUntil(
        "the delivery of the later item",
        async () =>
          hook
            .attempts("after-registration")
            .some((a) => a.body.includes(after))
            ? true
            : undefined,
        signal,
      );
      const bodies = hook.attempts("after-registration").map((a) => a.body);
      for (const id of before) {
        expect(
          bodies.some((b) => b.includes(id)),
          id,
        ).toBe(false);
      }
      expect(
        (await client.listWebhookDeliveries(sub.id)).data.data,
      ).toHaveLength(1);
    } finally {
      await hook.close();
    }
  });

  it("lists a subscription's deliveries newest first", async ({ signal }) => {
    const hook = await startScriptedReceiver(() => ({ status: 200 }));
    try {
      const sub = await subscribe(hook, "newest-first");
      const written: string[] = [];
      for (let i = 0; i < 3; i++)
        written.push(await makeNote(`newest-${String(i)}`));
      await pollUntil(
        "all three deliveries",
        async () =>
          hook.attempts("newest-first").length >= 3 ? true : undefined,
        signal,
      );
      const eventIds = new Map(
        hook.attempts("newest-first").map((a) => {
          const body = JSON.parse(a.body) as {
            delivery_id: string;
            event_id: string;
          };
          return [body.delivery_id, BigInt(body.event_id)] as const;
        }),
      );
      const rows = await pollUntil(
        "three delivery rows",
        async () => {
          const listed = (await client.listWebhookDeliveries(sub.id)).data.data;
          return listed.length === 3 ? listed : undefined;
        },
        signal,
      );
      const order = rows.map((r) => eventIds.get(r.id)!);
      expect(order).toEqual([...order].sort((a, b) => (a > b ? -1 : 1)));
      expect(rows.map((r) => r.created_at)).toEqual(
        [...rows.map((r) => r.created_at)].sort().reverse(),
      );
    } finally {
      await hook.close();
    }
  });

  it("shows subscription configuration with maker identity on reads", async () => {
    const keys = [
      "active",
      "created_at",
      "events",
      "id",
      "secret",
      "type_filter",
      "updated_at",
      "url",
      "version",
    ];
    const created = await client.createWebhook({
      url: receiver.hookUrl("shape"),
      events: ["item.created"],
      type_filter: "core.note",
    });
    expect(created.status).toBe(201);
    trackWebhook(ctx, created.data.id, client);
    expect(Object.keys(created.data).sort()).toEqual(keys);

    const fetched = await client.getWebhook(created.data.id);
    expect(Object.keys(fetched.data).sort()).toEqual([...keys, "maker"].sort());
    const updated = await client.updateWebhook(created.data.id, {
      active: false,
    });
    expect(Object.keys(updated.data).sort()).toEqual(keys);
    expect(updated.data.secret).toMatch(/^\*+[0-9a-f]{4}$/);
    const listed = await client.listWebhooks();
    const mine = listed.data.data.find((w) => w.id === created.data.id);
    expect(Object.keys(mine ?? {}).sort()).toEqual([...keys, "maker"].sort());
    expect(listed.data.next_cursor).toBeNull();
  });

  it("starts a subscription at version 1, advances it only with a change to url, events, type_filter or active, and not with a delivery outcome", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver(() => ({ status: 500 }));
    try {
      const sub = await subscribe(hook, "versioned");
      const read = async () => (await client.getWebhook(sub.id)).data;
      expect((await read()).version).toBe(1);
      const listed = await client.listWebhooks();
      expect(listed.data.data.find((w) => w.id === sub.id)?.version).toBe(1);

      await makeNote("versioned");
      await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
      expect((await read()).version).toBe(1);

      const steps: [Record<string, unknown>, number][] = [
        [{ events: ["item.created", "item.trashed"] }, 2],
        [{ type_filter: "core.note" }, 3],
        [{ type_filter: null }, 4],
        [{ active: false }, 5],
        [{ url: hook.hookUrl("versioned-elsewhere") }, 6],
      ];
      for (const [change, version] of steps) {
        const patched = await client.updateWebhook(sub.id, change);
        expect(patched.ok, JSON.stringify(patched.error)).toBe(true);
        expect(patched.data.version, JSON.stringify(change)).toBe(version);
        expect((await read()).version).toBe(version);
      }

      const before = (await read()).updated_at;
      const unchanged = await client.updateWebhook(sub.id, {
        url: hook.hookUrl("versioned-elsewhere"),
        events: ["item.created", "item.trashed"],
        type_filter: null,
        active: false,
      });
      expect(unchanged.ok).toBe(true);
      expect(unchanged.data.version).toBe(6);
      expect((await read()).version).toBe(6);
      expect(unchanged.data.updated_at).toBe(before);
      expect((await read()).updated_at).toBe(before);

      const together = await client.updateWebhook(sub.id, {
        events: ["item.created"],
        active: true,
      });
      expect(together.ok, JSON.stringify(together.error)).toBe(true);
      expect(together.data.version).toBe(7);
      expect((await read()).version).toBe(7);
    } finally {
      await hook.close();
    }
  });

  it("changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing", async ({
    signal,
  }) => {
    const hook = await startScriptedReceiver(() => ({ status: 500 }));
    try {
      const sub = await subscribe(hook, "raced");
      await makeNote("raced");
      await deliveryOf(sub.id, (r) => r.attempt === 1, signal);
      const read = await client.getWebhook(sub.id);
      const seen = read.data.version;

      const first = await client.updateWebhook(sub.id, {
        events: ["item.created", "item.updated"],
        version: seen,
      });
      expect(first.ok, JSON.stringify(first.error)).toBe(true);
      expect(first.data.version).toBe(seen + 1);
      const audited = async () =>
        (
          await client.listAudit({
            action: "webhook.update",
            resource_id: sub.id,
          })
        ).data.data.length;
      const before = await audited();

      const second = await client.updateWebhook(sub.id, {
        events: ["item.trashed"],
        url: hook.hookUrl("raced-elsewhere"),
        active: false,
        version: seen,
      });
      expect(second.status).toBe(409);
      expect(second.error?.error.code).toBe("version_conflict");
      expect(second.error?.error.details?.version).toBe(seen + 1);

      const now = (await client.getWebhook(sub.id)).data;
      expect(now.version).toBe(seen + 1);
      expect(now.events).toEqual(["item.created", "item.updated"]);
      expect(now.url).toBe(hook.hookUrl("raced"));
      expect(now.active).toBe(true);
      expect(now.updated_at).toBe(first.data.updated_at);
      expect(await audited()).toBe(before);
      const rows = await client.listWebhookDeliveries(sub.id);
      expect(rows.data.data.map((r) => r.status)).toEqual(["pending"]);

      const current = await client.updateWebhook(sub.id, {
        active: false,
        version: seen + 1,
      });
      expect(current.ok, JSON.stringify(current.error)).toBe(true);
      expect(current.data.version).toBe(seen + 2);

      const written = await client.rawRequest<{ version: number }>(
        `/webhooks/${sub.id}`,
        {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: `{"active":false,"version":${seen + 2}.0}`,
        },
      );
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      expect(written.data.version).toBe(seen + 2);

      for (const version of [0, -1, 1.5, 2 ** 53, 1e300, "2", null]) {
        const refused = await client.rawRequest(`/webhooks/${sub.id}`, {
          method: "PATCH",
          body: { active: true, version },
        });
        expect(refused.status, JSON.stringify(version)).toBe(400);
        expect(refused.error?.error.code).toBe("validation_error");
      }
    } finally {
      await hook.close();
    }
  });

  it("refuses a change that names no version with 400 missing_required_field, changing nothing", async () => {
    const hook = await startScriptedReceiver(() => ({ status: 200 }));
    try {
      const sub = await subscribe(hook, "unversioned");
      const read = (await client.getWebhook(sub.id)).data;

      const refused = await client.rawRequest(`/webhooks/${sub.id}`, {
        method: "PATCH",
        body: { active: false },
      });
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("missing_required_field");
      expect(refused.error?.error.details?.field).toBe("version");
      await expectMatchesSchema("PATCH", "/webhooks/{id}", 400, refused.error);
      expect((await client.getWebhook(sub.id)).data).toEqual(read);

      // The witness: the same change naming the version is taken.
      const taken = await client.rawRequest<{ active: boolean }>(
        `/webhooks/${sub.id}`,
        { method: "PATCH", body: { active: false, version: read.version } },
      );
      expect(taken.status, JSON.stringify(taken.error)).toBe(200);
      expect(taken.data.active).toBe(false);
    } finally {
      await hook.close();
    }
  });

  it("signs deliveries under a secret the caller supplied, returned whole on creation, at the time of the attempt", async ({
    signal,
  }) => {
    const secret = "supplied-secret-".padEnd(40, "s");
    const hook = await startScriptedReceiver(() => ({ status: 200 }));
    try {
      const created = await client.createWebhook({
        url: hook.hookUrl("supplied"),
        events: ["item.created"],
        secret,
      });
      expect(created.status).toBe(201);
      trackWebhook(ctx, created.data.id, client);
      hook.webhooks.push({ id: created.data.id, owner: client });
      expect(created.data.secret).toBe(secret);
      await makeNote("supplied");
      await pollUntil(
        "the delivery",
        async () => (hook.attempts("supplied").length >= 1 ? true : undefined),
        signal,
      );
      const [attempt] = hook.attempts("supplied") as [Attempt];
      expectSignedBy({ ...attempt, path: "" }, secret);
      expect(
        Math.abs(signedAt(attempt) - Date.now() / 1000),
      ).toBeLessThanOrEqual(60);
    } finally {
      await hook.close();
    }
  });

  it("records an unreachable receiver and one that does not answer as pending, naming no address", async ({
    signal,
  }) => {
    const closed = await startScriptedReceiver(() => ({ status: 200 }));
    const closedUrl = closed.hookUrl("unreachable");
    await closed.close();
    const sockets = new Set<import("node:net").Socket>();
    const silent = createServer(() => undefined);
    silent.on("connection", (socket) => {
      sockets.add(socket);
      socket.on("close", () => sockets.delete(socket));
    });
    await new Promise<void>((resolve) =>
      silent.listen(0, "127.0.0.1", resolve),
    );
    const silentPort = (silent.address() as { port: number }).port;
    const unreachableIds: string[] = [];
    try {
      const unreachable = await client.createWebhook({
        url: closedUrl,
        events: ["item.created"],
      });
      const timedOut = await client.createWebhook({
        url: `http://127.0.0.1:${String(silentPort)}/hook/silent`,
        events: ["item.created"],
      });
      expect(unreachable.status).toBe(201);
      expect(timedOut.status).toBe(201);
      trackWebhook(ctx, unreachable.data.id, client);
      trackWebhook(ctx, timedOut.data.id, client);
      unreachableIds.push(unreachable.data.id, timedOut.data.id);
      await makeNote("no-answer");

      const first = await deliveryOf(
        unreachable.data.id,
        (r) => r.attempt === 1,
        signal,
      );
      expect(first).toMatchObject({
        status: "pending",
        status_code: null,
        error: "The receiver could not be reached.",
      });
      const second = await deliveryOf(
        timedOut.data.id,
        (r) => r.attempt === 1,
        signal,
      );
      expect(second).toMatchObject({
        status: "pending",
        status_code: null,
        error: "The receiver did not answer in time.",
      });
      for (const row of [first, second]) {
        expect(row.error).not.toMatch(/127\.0\.0\.1|:\d{4,5}/);
      }
    } finally {
      for (const id of unreachableIds) await client.deleteWebhook(id);
      for (const socket of sockets) socket.destroy();
      await new Promise<void>((resolve) => silent.close(() => resolve()));
    }
  });

  it("settles a pending delivery unsent when its key no longer holds webhooks.manage", async ({
    signal,
  }) => {
    const owner = await keyWith("manage-removed", {
      type_permissions: { "*": "read" },
    });
    const hook = await startScriptedReceiver((label, n) => ({
      status: label === "control" && n > 1 ? 200 : 500,
    }));
    try {
      const sub = await subscribe(hook, "manage-removed", owner.client);
      const control = await subscribe(hook, "control");
      await makeNote("manage-removed");
      await deliveryOf(sub.id, (r) => r.attempt === 1, signal, owner.client);
      await deliveryOf(control.id, (r) => r.attempt === 1, signal);

      const removed = await client.updateKey(owner.id, { permissions: [] });
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
      const lastFirst = Math.max(
        hook.attempts("manage-removed")[0]!.at,
        hook.attempts("control")[0]!.at,
      );
      await waitForRetries(
        () =>
          hook.attempts("control").length >= 2 &&
          Date.now() >= lastFirst + 1500,
        "the retry of the control subscription",
        signal,
      );
      expect(hook.attempts("manage-removed")).toHaveLength(1);

      const restored = await client.updateKey(owner.id, {
        permissions: ["webhooks.manage"],
      });
      expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
      expect(
        await deliveryOf(sub.id, () => true, signal, owner.client),
      ).toMatchObject({
        status: "canceled",
        succeeded: false,
        error:
          "The credential the subscription belongs to no longer stands or no longer holds webhooks.manage.",
        status_code: 500,
        attempt: 1,
      });
    } finally {
      await hook.close();
    }
  });

  it("delivers an edge event under a type_filter that selects neither of its items", async ({
    signal,
  }) => {
    const edgeType = await registerEdgeType("filtered-edge");
    const created = await client.createWebhook({
      url: receiver.hookUrl("filtered-edge"),
      events: ["edge.created"],
      type_filter: "core.task",
    });
    expect(created.status).toBe(201);
    trackWebhook(ctx, created.data.id, client);

    const source = await makeNote("filtered-edge-source");
    const target = await makeNote("filtered-edge-target");
    const edgeId = await link(source, target, edgeType);
    const delivered = await receiver.waitFor(
      (r) => r.path === "/hook/filtered-edge" && r.body.includes(edgeId),
      signal,
    );
    expect(delivered.headers["x-marfa-event-type"]).toBe("edge.created");
  });

  it("delivers an edge event only where the key may read the edge's kind", async ({
    signal,
  }) => {
    const seenKind = await registerEdgeType("kind-seen");
    const unseenKind = await registerEdgeType("kind-unseen");
    const owner = await keyWith("kind-owner", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { [seenKind]: "read" },
    });
    const narrow = await owner.client.createWebhook({
      url: receiver.hookUrl("kind-narrow"),
      events: ["edge.created"],
    });
    expect(narrow.status).toBe(201);
    trackWebhook(ctx, narrow.data.id, owner.client);
    // The witness that both edges were announced and could be sent: a
    // subscription of the run's own key, which reads every kind.
    const wide = await client.createWebhook({
      url: receiver.hookUrl("kind-wide"),
      events: ["edge.created"],
    });
    expect(wide.status).toBe(201);
    trackWebhook(ctx, wide.data.id, client);

    const target = await makeNote("kind-target");
    const source = await makeNote("kind-source");
    // The readable kind is written last, so its delivery says the one before
    // it was already decided.
    const hidden = await link(source, target, unseenKind);
    const readable = await link(source, target, seenKind);

    for (const edge of [hidden, readable]) {
      await receiver.waitFor(
        (r) => r.path === "/hook/kind-wide" && r.body.includes(edge),
        signal,
      );
    }
    const delivered = await receiver.waitFor(
      (r) => r.path === "/hook/kind-narrow" && r.body.includes(readable),
      signal,
    );
    expect(delivered.headers["x-marfa-event-type"]).toBe("edge.created");
    expect(
      receiver.received.filter(
        (r) => r.path === "/hook/kind-narrow" && r.body.includes(hidden),
      ),
      "an owner that may not read the kind was sent an edge of it",
    ).toHaveLength(0);
    const rows = await owner.client.listWebhookDeliveries(narrow.data.id);
    expect(rows.ok, JSON.stringify(rows.error)).toBe(true);
    expect(rows.data.data).toHaveLength(1);
    expect(rows.data.data[0]).toMatchObject({
      webhook_id: narrow.data.id,
      event_type: "edge.created",
    });
  });

  it("delivers an edge event only where the key may read the type its from item had when the event was published", async ({
    signal,
  }) => {
    const edgeType = await registerEdgeType("published-source");
    const owner = await keyWith("published-source-owner", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const both = await keyWith("published-source-both", {
      type_permissions: { "core.note": "read", "core.task": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrow = await owner.client.createWebhook({
      url: receiver.hookUrl("source-narrow"),
      events: ["edge.created"],
    });
    expect(narrow.status).toBe(201);
    trackWebhook(ctx, narrow.data.id, owner.client);
    // The witness that the edge was announced and could be sent: a
    // subscription whose key reads the source's type as well as the edge's
    // kind.
    const witness = await both.client.createWebhook({
      url: receiver.hookUrl("source-witness"),
      events: ["edge.created"],
    });
    expect(witness.status).toBe(201);
    trackWebhook(ctx, witness.data.id, both.client);

    // Both ends of every edge are notes the owner reads, and the kind is one
    // it reads, so the type of the source is the only thing it may not read.
    const target = await makeNote("source-target");
    const hiddenSource = await makeTask("source-hidden");
    const readableSource = await makeNote("source-readable");
    // The readable source is written last, so its delivery says the one
    // before it was already decided.
    const hidden = await link(hiddenSource, target, edgeType);
    const readable = await link(readableSource, target, edgeType);

    for (const edge of [hidden, readable]) {
      const delivered = await receiver.waitFor(
        (r) => r.path === "/hook/source-witness" && r.body.includes(edge),
        signal,
      );
      expect(delivered.headers["x-marfa-event-type"]).toBe("edge.created");
    }
    await receiver.waitFor(
      (r) => r.path === "/hook/source-narrow" && r.body.includes(readable),
      signal,
    );
    expect(
      receiver.received.filter(
        (r) => r.path === "/hook/source-narrow" && r.body.includes(hidden),
      ),
      "an owner that may not read the source's type was sent the edge",
    ).toHaveLength(0);
    const rows = await owner.client.listWebhookDeliveries(narrow.data.id);
    expect(rows.ok, JSON.stringify(rows.error)).toBe(true);
    expect(rows.data.data).toHaveLength(1);

    // The type the source had when the event was published decides, so a
    // retype after the first attempt changes nothing about a retry. The
    // receiver refuses the first attempt, and the retype comes between it and
    // the retry.
    let refuse = true;
    const hook = await startScriptedReceiver(() => ({
      status: refuse ? 500 : 200,
    }));
    try {
      const sub = await subscribe(hook, "retyped", owner.client, [
        "edge.created",
      ]);
      const source = await client.createItem(
        createNote({
          source: ctx.source,
          properties: { body: "hook-retyped" },
        }),
      );
      expect(source.ok, JSON.stringify(source.error)).toBe(true);
      trackItem(ctx, source.data.item.id);
      const retypedEdge = await link(source.data.item.id, target, edgeType);
      await pollUntil(
        "the first attempt",
        async () => (hook.attempts("retyped").length >= 1 ? true : undefined),
        signal,
      );
      const [first] = hook.attempts("retyped") as [Attempt];
      // The witness: the event was sent while its source was a note.
      expect(JSON.parse(first.body)).toMatchObject({
        event_type: "edge.created",
        from_type: "core.note",
        edge: { id: retypedEdge },
      });

      const retyped = await client.updateItem(source.data.item.id, {
        version: source.data.item.version,
        type: "core.task",
        retype: true,
        properties: { title: "hook-retyped" },
      });
      expect(retyped.ok, JSON.stringify(retyped.error)).toBe(true);
      expect(retyped.data.item.type).toBe("core.task");

      refuse = false;
      await waitForRetries(
        () => hook.attempts("retyped").length >= 2,
        "the retry",
        signal,
      );
      const [, retry] = hook.attempts("retyped") as [Attempt, Attempt];
      expect(JSON.parse(retry.body)).toMatchObject({
        from_type: "core.note",
        edge: { id: retypedEdge },
      });
      const settled = await deliveryOf(
        sub.id,
        (r) => r.status === "succeeded",
        signal,
        owner.client,
      );
      expect(settled.attempt).toBe(2);
    } finally {
      await hook.close();
    }
  });

  describe("and the source filter of the subscription's credential", () => {
    const writer = async (label: string) =>
      keyWith(label, {
        type_permissions: { "*": "write" },
        edge_permissions: { "*": "write" },
      });
    const filterOf = (shown: string) => ({
      types: ["core.note"],
      sources: [shown],
    });
    const written = async (
      by: MarfaClient,
      type: "core.note" | "core.task",
    ): Promise<string> => {
      const r = await by.createItem(
        type === "core.note"
          ? createNote({ properties: { body: `hook-source-filter` } })
          : createTask({ properties: { title: `hook-source-filter` } }),
      );
      expect(r.ok, JSON.stringify(r.error)).toBe(true);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };
    const linked = async (
      by: MarfaClient,
      source: string,
      target: string,
      edgeType: string,
    ): Promise<string> => {
      const r = await by.createEdge({
        from_id: source,
        to_id: target,
        edge_type: edgeType,
      });
      expect(r.ok, JSON.stringify(r.error)).toBe(true);
      trackEdge(ctx, r.data.edge.id);
      return r.data.edge.id;
    };
    const deliveredIds = (label: string): string[] =>
      receiver.received
        .filter((r) => r.path === `/hook/${label}`)
        .map((r) => {
          const body = JSON.parse(r.body) as {
            item?: { id: string };
            edge?: { id: string };
          };
          return (body.item ?? body.edge)!.id;
        });

    it("delivers no item or edge event whose source item the filter hides", async ({
      signal,
    }) => {
      const shown = await writer("source-filter-shown");
      const hidden = await writer("source-filter-hidden");
      const reach = {
        type_permissions: { "*": "read" },
        edge_permissions: { "*": "read" },
      };
      const shownSource = `${ctx.source}-source-filter-shown`;
      const filtered = await keyWith("source-filter-filtered", {
        ...reach,
        enforcement_override: { source_filter: filterOf(shownSource) },
      });
      const witness = await keyWith("source-filter-witness", reach);
      const events = ["item.created", "edge.created"];
      const subs: Record<string, string> = {};
      for (const [label, owner] of [
        ["source-filter-filtered", filtered],
        ["source-filter-witness", witness],
      ] as const) {
        const created = await owner.client.createWebhook({
          url: receiver.hookUrl(label),
          events,
        });
        expect(created.status, JSON.stringify(created.error)).toBe(201);
        trackWebhook(ctx, created.data.id, owner.client);
        subs[label] = created.data.id;
      }
      const edgeType = await registerEdgeType("source-filter");

      const shownNote = await written(shown.client, "core.note");
      const hiddenNote = await written(hidden.client, "core.note");
      const hiddenTask = await written(hidden.client, "core.task");
      const hiddenToShown = await linked(
        hidden.client,
        hiddenNote,
        shownNote,
        edgeType,
      );
      const shownToHidden = await linked(
        shown.client,
        shownNote,
        hiddenNote,
        edgeType,
      );
      const sentinel = await written(shown.client, "core.note");

      for (const label of ["source-filter-filtered", "source-filter-witness"]) {
        await receiver.waitFor(
          (r) => r.path === `/hook/${label}` && r.body.includes(sentinel),
          signal,
        );
      }
      // The witness: every event was deliverable.
      await pollUntil(
        "the witness's deliveries",
        async () =>
          deliveredIds("source-filter-witness").length >= 6 ? true : undefined,
        signal,
      );
      expect(deliveredIds("source-filter-witness").sort()).toEqual(
        [
          shownNote,
          hiddenNote,
          hiddenTask,
          hiddenToShown,
          shownToHidden,
          sentinel,
        ].sort(),
      );
      // The scheduler examines events in order, so with the sentinel
      // scheduled nothing before it is still to come.
      const rows = await filtered.client.listWebhookDeliveries(
        subs["source-filter-filtered"]!,
      );
      expect(rows.ok).toBe(true);
      expect(rows.data.data).toHaveLength(4);
      await pollUntil(
        "the filtered deliveries",
        async () =>
          deliveredIds("source-filter-filtered").length >= 4 ? true : undefined,
        signal,
      );
      expect(deliveredIds("source-filter-filtered").sort()).toEqual(
        [shownNote, hiddenTask, shownToHidden, sentinel].sort(),
      );
    });

    it("settles unsent a pending delivery whose source the credential's filter comes to hide, and sends nothing later from that source", async ({
      signal,
    }) => {
      const shown = await writer("narrowed-source-shown");
      const hidden = await writer("narrowed-source-hidden");
      const shownSource = `${ctx.source}-narrowed-source-shown`;
      const owner = await keyWith("narrowed-source-owner", {
        type_permissions: { "*": "read" },
      });
      let refuse = true;
      const hook = await startScriptedReceiver((label, n) => ({
        status: label === "control" ? (n > 1 ? 200 : 500) : refuse ? 500 : 200,
      }));
      try {
        const narrowed = await subscribe(hook, "narrowed-source", owner.client);
        const control = await subscribe(hook, "control");
        const before = await written(hidden.client, "core.note");
        const pending = await deliveryOf(
          narrowed.id,
          (r) => r.attempt === 1,
          signal,
          owner.client,
        );
        await deliveryOf(control.id, (r) => r.attempt === 1, signal);
        expect(pending).toMatchObject({ status: "pending", status_code: 500 });
        // The witness: the pending attempt carried the hidden source's item.
        expect(hook.attempts("narrowed-source")[0]!.body).toContain(before);

        const update = await client.updateKey(owner.id, {
          enforcement_override: { source_filter: filterOf(shownSource) },
        });
        expect(update.ok, JSON.stringify(update.error)).toBe(true);
        refuse = false;
        const lastFirst = Math.max(
          hook.attempts("narrowed-source")[0]!.at,
          hook.attempts("control")[0]!.at,
        );
        await waitForRetries(
          () =>
            hook.attempts("control").length >= 2 &&
            Date.now() >= lastFirst + 1500,
          "the retry of the control subscription",
          signal,
        );
        const row = await deliveryOf(
          narrowed.id,
          () => true,
          signal,
          owner.client,
        );
        expect(row).toMatchObject({
          id: pending.id,
          status: "canceled",
          error:
            "The credential the subscription belongs to may not read this event.",
          attempt: 1,
        });

        const after = await written(hidden.client, "core.note");
        const sentinel = await written(shown.client, "core.note");
        await pollUntil(
          "the sentinel's delivery",
          async () =>
            hook
              .attempts("narrowed-source")
              .some((a) => a.body.includes(sentinel))
              ? true
              : undefined,
          signal,
        );
        expect(
          hook
            .attempts("narrowed-source")
            .filter((a) => a.body.includes(after)),
        ).toEqual([]);
        expect(hook.attempts("narrowed-source")).toHaveLength(2);
      } finally {
        await hook.close();
      }
    });
  });
});
