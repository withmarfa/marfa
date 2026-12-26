import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { createNote, createTask } from "../../generators/items.js";
import {
  HOLD,
  idsWith,
  jobOf,
  mark,
  queue,
  rowsAndChunk,
  seed,
} from "../../utils/bulk-jobs.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  HOUR_MS,
  MINUTE_MS,
  movedClock,
  runJob,
} from "../../utils/moved-clock.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

let server: FreshServer;
let working: MarfaClient;
let receiver: Receiver;
let origin: string;
let cookie: string;

beforeAll(async () => {
  server = await bootFreshServer("app-standing-scopes");
  working = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  receiver = await startReceiver();
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await receiver.close();
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function refresh(
  clientId: string,
  refreshToken: string,
  scope?: string,
): Promise<{ accessToken: string; refreshToken: string; scope: string }> {
  const body = new URLSearchParams({
    grant_type: "refresh_token",
    refresh_token: refreshToken,
    client_id: clientId,
  });
  if (scope !== undefined) body.set("scope", scope);
  const response = await fetch(`${server.apiUrl}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body,
  });
  const answered = (await response.json()) as {
    access_token?: string;
    refresh_token?: string;
    scope?: string;
  };
  if (
    response.status !== 200 ||
    answered.access_token === undefined ||
    answered.refresh_token === undefined
  ) {
    throw new Error(
      `the refresh was refused: ${String(response.status)} ${JSON.stringify(answered)}`,
    );
  }
  return {
    accessToken: answered.access_token,
    refreshToken: answered.refresh_token,
    scope: answered.scope ?? "",
  };
}

function clientFor(accessToken: string): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: accessToken });
}

async function grantOf(
  clientId: string,
): Promise<{ id: string; scopes: string[] }> {
  const listed = await fetch(`${server.apiUrl}/grants`, {
    headers: { authorization: `Bearer ${server.managementKey}` },
  });
  expect(listed.status).toBe(200);
  const body = (await listed.json()) as {
    data: { id: string; client_id: string; scopes: string[] }[];
  };
  const grant = body.data.find((row) => row.client_id === clientId);
  expect(grant, "the approved app is not listed").toBeDefined();
  return grant!;
}

async function expectTask(
  path: string,
  label: string,
  signal: AbortSignal,
): Promise<void> {
  const task = await working.createItem(
    createTask({ properties: { title: `standing-${label}-task` } }),
  );
  expect(task.ok, JSON.stringify(task.error)).toBe(true);
  await receiver.waitFor(
    (delivery) =>
      delivery.path === `/hook/${path}` &&
      delivery.body.includes(task.data.item.id),
    signal,
  );
}

// The task first, then the note. The note arriving says the task was not
// merely still on its way.
async function expectNoTask(
  path: string,
  label: string,
  signal: AbortSignal,
): Promise<void> {
  const task = await working.createItem(
    createTask({ properties: { title: `standing-${label}-task` } }),
  );
  const note = await working.createItem(
    createNote({ properties: { body: `standing-${label}-note` } }),
  );
  expect(task.ok, JSON.stringify(task.error)).toBe(true);
  expect(note.ok, JSON.stringify(note.error)).toBe(true);
  await receiver.waitFor(
    (delivery) =>
      delivery.path === `/hook/${path}` &&
      delivery.body.includes(note.data.item.id),
    signal,
  );
  expect(
    receiver.received.some(
      (delivery) =>
        delivery.path === `/hook/${path}` &&
        delivery.body.includes(task.data.item.id),
    ),
  ).toBe(false);
}

// Through the browser: an owner may check only ten device codes in fifteen minutes.
async function appHolding(
  scopes: readonly string[],
): Promise<{ clientId: string; token: string; refreshToken: string }> {
  const scope = [...scopes, "offline_access"].join(" ");
  const { clientId } = await registerApp(server, scope);
  const issued = await connect(server, origin, cookie, { clientId }, scope);
  return {
    clientId,
    token: issued.access_token!,
    refreshToken: issued.refresh_token!,
  };
}

async function halfDoneJob(
  tag: string,
  signal: AbortSignal,
): Promise<{
  app: Awaited<ReturnType<typeof appHolding>>;
  id: string;
  rows: number;
  done: number;
}> {
  const { rows } = await rowsAndChunk(working, signal);
  await seed(working, tag, rows);
  const app = await appHolding(["core.note:write"]);
  await server.setFault(HOLD.betweenChunks);
  const id = await mark(clientFor(app.token), tag, `${tag}-done`);
  await server.waitForHold(HOLD.betweenChunks, signal);
  const held = await jobOf(clientFor(app.token), id);
  expect(held.succeeded).toBeGreaterThan(0);
  expect(held.succeeded).toBe(held.processed);
  expect(held.processed).toBeLessThan(rows);
  return { app, id, rows, done: held.processed };
}

describe("an app token and the grant behind it", () => {
  it("goes on running a job a write token queued after a later token of the grant is read only", async ({
    signal,
  }) => {
    const tag = "standing-later-read";
    const made = await working.createItem(
      createNote({ properties: { body: tag }, tags: [tag] }),
    );
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const app = await approvedApp(server, [
      "core.note:write",
      "offline_access",
    ]);
    const writer = clientFor(app.token);
    expect(app.refreshToken).toBeDefined();

    // Held at claim so the later token exists before the job writes. One item
    // would otherwise finish under the token that queued it.
    await server.setFault(HOLD.claimed);
    try {
      const queued = await writer.bulkAction({
        action: "update_tags",
        add: [`${tag}-done`],
        filter: { tags: [tag] },
      });
      expect(queued.status, JSON.stringify(queued.error)).toBe(202);
      await server.waitForHold(HOLD.claimed, signal);
      const narrowed = await refresh(
        app.clientId,
        app.refreshToken!,
        "core.note:read",
      );
      expect(narrowed.scope.split(" ")).toContain("core.note:read");
      expect(narrowed.scope.split(" ")).not.toContain("core.note:write");
      const reader = clientFor(narrowed.accessToken);
      const direct = await reader.addTags(made.data.item.id, [`${tag}-direct`]);
      expect(direct.status).toBe(403);

      await server.clearFault();
      const ended = await reader.pollBulkActionToTerminal(
        (queued.data as { id: string }).id,
        signal,
      );
      expect(ended.status).toBe("completed");
      expect(ended.succeeded).toBe(1);
      const after = await working.getItem(made.data.item.id);
      expect(after.data.metadata.tags).toContain(`${tag}-done`);
    } finally {
      await server.clearFault();
    }
  }, 180_000);

  it("completes a job a live token queues after a refresh of its chain to fewer scopes", async ({
    signal,
  }) => {
    const tag = "standing-queued-after";
    const made = await working.createItem(
      createNote({ properties: { body: tag }, tags: [tag] }),
    );
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const app = await appHolding(["core.note:write"]);
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken,
      "core.note:read",
    );
    const id = await mark(clientFor(app.token), tag, `${tag}-done`);
    const ended = await clientFor(
      narrowed.accessToken,
    ).pollBulkActionToTerminal(id, signal);
    expect(ended).toMatchObject({
      status: "completed",
      matched: 1,
      succeeded: 1,
      errored: 0,
    });
  }, 180_000);

  it("finishes a job a refresh of its chain to fewer scopes met half done", async ({
    signal,
  }) => {
    const { app, id, rows } = await halfDoneJob("standing-half-done", signal);
    try {
      const narrowed = await refresh(
        app.clientId,
        app.refreshToken,
        "core.note:read",
      );
      await server.clearFault();
      const ended = await clientFor(
        narrowed.accessToken,
      ).pollBulkActionToTerminal(id, signal);
      expect(ended).toMatchObject({
        status: "completed",
        succeeded: rows,
        errored: 0,
      });
    } finally {
      await server.clearFault();
    }
  }, 180_000);

  it("refuses what is left of a job once its app's grant is narrowed", async ({
    signal,
  }) => {
    const tag = "standing-grant-job";
    const { app, id, rows, done } = await halfDoneJob(tag, signal);
    try {
      const grant = await grantOf(app.clientId);
      const narrowed = await controlRequest(
        server.controlSocket,
        `/grants/${grant.id}`,
        {
          method: "PATCH",
          body: { expected_scopes: grant.scopes, scopes: ["core.note:read"] },
        },
      );
      expect(narrowed.status, JSON.stringify(narrowed.body)).toBe(200);
      await server.clearFault();
      // The narrowing ended every token of the app.
      const local = new MarfaClient({
        baseUrl: server.apiUrl,
        controlSocket: server.controlSocket,
      });
      const ended = await local.pollBulkActionToTerminal(id, signal);
      expect(ended).toMatchObject({
        status: "completed",
        succeeded: done,
        errored: rows - done,
      });
      const refused = ended.result?.errors ?? [];
      expect(new Set(refused.map((error) => error.code))).toEqual(
        new Set(["type_not_permitted"]),
      );
      expect(await idsWith(working, `${tag}-done`)).toHaveLength(done);
    } finally {
      await server.clearFault();
    }
  }, 180_000);

  it("completes a live token's purges, queued before and after a refresh of its chain without items.purge", async ({
    signal,
  }) => {
    const binned = async (tag: string): Promise<string> => {
      const made = await working.createItem(
        createNote({ properties: { body: tag }, tags: [tag] }),
      );
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      expect((await working.deleteItem(made.data.item.id)).ok).toBe(true);
      return made.data.item.id;
    };
    const items = [
      await binned("standing-purge-before"),
      await binned("standing-purge-after"),
    ];
    const app = await appHolding(["core.note:write", "items.purge"]);
    const purge = (tag: string): Promise<string> =>
      queue(clientFor(app.token), {
        action: "purge",
        confirm: "PURGE",
        filter: { tags: [tag], state: "trashed" },
      });
    // Held at claim so the refresh lands before the first job purges.
    await server.setFault(HOLD.claimed);
    try {
      const jobs = [await purge("standing-purge-before")];
      await server.waitForHold(HOLD.claimed, signal);
      const narrowed = await refresh(
        app.clientId,
        app.refreshToken,
        "core.note:write",
      );
      jobs.push(await purge("standing-purge-after"));
      await server.clearFault();
      const holder = clientFor(narrowed.accessToken);
      for (const id of jobs) {
        const ended = await holder.pollBulkActionToTerminal(id, signal);
        expect(ended, JSON.stringify(ended)).toMatchObject({
          status: "completed",
          succeeded: 1,
        });
      }
    } finally {
      await server.clearFault();
    }
    for (const id of items) {
      expect((await working.getItem(id)).status).toBe(404);
    }
  }, 180_000);

  it("proves through a job only a file the token that queued it could read", async ({
    signal,
  }) => {
    const bytes = new TextEncoder().encode("standing: a file's own bytes");
    const sent = await working.uploadBlob(bytes, "text/plain");
    expect(sent.status, JSON.stringify(sent.error)).toBe(201);
    const { hash } = sent.data;
    const file = await working.createItem({
      type: "core.file",
      properties: {
        title: "standing.txt",
        blob_ref: hash,
        mime_type: "text/plain",
        size_bytes: bytes.byteLength,
      },
    });
    expect(file.status, JSON.stringify(file.error)).toBe(201);
    const app = await appHolding(["core.note:write", "core.file:read"]);
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken,
      "core.note:write",
    );
    const narrow = clientFor(narrowed.accessToken);
    expect((await narrow.downloadBlob(hash)).status).toBe(404);

    const namedByJob = async (as: MarfaClient, tag: string): Promise<void> => {
      const made = await working.createItem(
        createNote({ properties: { body: tag }, tags: [tag] }),
      );
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const id = await queue(as, {
        action: "update_properties",
        patch: { body: `![it](${hash})` },
        filter: { tags: [tag] },
      });
      const ended = await as.pollBulkActionToTerminal(id, signal);
      expect(ended).toMatchObject({ status: "completed", succeeded: 1 });
    };
    await namedByJob(narrow, "standing-proof-narrow");
    expect((await narrow.downloadBlob(hash)).status).toBe(404);

    // The witness: the same job, queued by a token that reads the file.
    const wider = await refresh(app.clientId, narrowed.refreshToken);
    await namedByJob(clientFor(wider.accessToken), "standing-proof-wide");
    expect((await narrow.downloadBlob(hash)).status).toBe(200);
  }, 180_000);

  it("names in a job's errors no blocking edge the token that queued it could not read", async ({
    signal,
  }) => {
    const edgeType = "mock.standing-holds";
    const registered = await working.registerEdgeType({
      id: edgeType,
      label: "Holds",
      cardinality: "many-to-many",
      cascade_on_delete: "block",
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const tag = "standing-blocked";
    const note = await working.createItem(
      createNote({ properties: { body: tag }, tags: [tag] }),
    );
    const task = await working.createItem(
      createTask({ properties: { title: tag } }),
    );
    const edge = await working.createEdge({
      from_id: task.data.item.id,
      to_id: note.data.item.id,
      edge_type: edgeType,
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    const reads = ["core.note:write", `edge.${edgeType}:read`];
    const app = await appHolding([...reads, "core.task:read"]);
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken,
      reads.join(" "),
    );
    const refusedJob = async (accessToken: string) => {
      const as = clientFor(accessToken);
      const id = await queue(as, {
        action: "transition",
        state: "trashed",
        filter: { tags: [tag] },
      });
      const ended = await as.pollBulkActionToTerminal(id, signal);
      expect(ended).toMatchObject({ status: "completed", errored: 1 });
      expect(ended.result?.errors?.[0]?.code).toBe("edge_constraint_violation");
      return JSON.stringify(ended);
    };
    const hidden = await refusedJob(narrowed.accessToken);
    expect(hidden).not.toContain(edge.data.edge.id);
    expect(hidden).not.toContain(task.data.item.id);

    // The witness: the same job, queued by a token that reads the task.
    const wider = await refresh(app.clientId, narrowed.refreshToken);
    expect(await refusedJob(wider.accessToken)).toContain(edge.data.edge.id);
  }, 180_000);

  it("does not write through a bulk job queued by a token that can only read", async ({
    signal,
  }) => {
    const tag = "standing-read-queues";
    const made = await working.createItem(
      createNote({ properties: { body: tag }, tags: [tag] }),
    );
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const app = await approvedApp(server, [
      "core.note:write",
      "offline_access",
    ]);
    expect(app.refreshToken).toBeDefined();
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken!,
      "core.note:read",
    );
    expect(narrowed.scope.split(" ")).toEqual(["core.note:read"]);
    const reader = clientFor(narrowed.accessToken);
    const direct = await reader.addTags(made.data.item.id, [`${tag}-direct`]);
    expect(direct.status, JSON.stringify(direct.error)).toBe(403);
    expect(direct.error?.error.code, JSON.stringify(direct.error)).toBe(
      "type_not_permitted",
    );

    // A bulk action only selects types this token can write, so a read token
    // queues a job that matches nothing and changes nothing.
    const marker = `${tag}-by-job`;
    const queued = await reader.bulkAction({
      action: "update_tags",
      add: [marker],
      filter: { tags: [tag] },
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const ended = await reader.pollBulkActionToTerminal(
      (queued.data as { id: string }).id,
      signal,
    );
    expect(ended).toMatchObject({
      status: "completed",
      matched: 0,
      succeeded: 0,
      errored: 0,
    });
    const after = await working.getItem(made.data.item.id);
    expect(after.data.metadata.tags).not.toContain(marker);
  }, 180_000);

  it("delivers a webhook only the types the registering token can read", async ({
    signal,
  }) => {
    const hidden = await working.createItem(
      createTask({ properties: { title: "standing-hidden-task" } }),
    );
    expect(hidden.ok, JSON.stringify(hidden.error)).toBe(true);
    const app = await approvedApp(server, [
      "core.note:read",
      "core.task:read",
      "webhooks.manage",
      "offline_access",
    ]);
    expect(app.refreshToken).toBeDefined();
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken!,
      "core.note:read webhooks.manage",
    );
    expect(narrowed.scope.split(" ")).toContain("core.note:read");
    expect(narrowed.scope.split(" ")).toContain("webhooks.manage");
    expect(narrowed.scope.split(" ")).not.toContain("core.task:read");
    const reader = clientFor(narrowed.accessToken);
    const listed = await reader.listItems({ type: "core.task", limit: 50 });
    if (listed.status === 200) {
      expect(listed.data.data.map((item) => item.id)).not.toContain(
        hidden.data.item.id,
      );
    } else {
      expect(listed.status).toBe(403);
    }

    const path = "standing-types";
    const created = await reader.createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);

    // The task first, then the note. The note arriving says the task was not
    // merely still on its way.
    const task = await working.createItem(
      createTask({ properties: { title: "standing-later-task" } }),
    );
    const note = await working.createItem(
      createNote({ properties: { body: "standing-visible-note" } }),
    );
    expect(task.ok, JSON.stringify(task.error)).toBe(true);
    expect(note.ok, JSON.stringify(note.error)).toBe(true);

    await receiver.waitFor(
      (delivery) =>
        delivery.path === `/hook/${path}` &&
        delivery.body.includes(note.data.item.id),
      signal,
    );
    const sent = receiver.received.filter(
      (delivery) => delivery.path === `/hook/${path}`,
    );
    expect(
      sent.some((delivery) => delivery.body.includes(task.data.item.id)),
    ).toBe(false);
  }, 180_000);

  it("stops delivering a webhook a type once its chain's newest token cannot read it", async ({
    signal,
  }) => {
    const app = await approvedApp(server, [
      "core.note:read",
      "core.task:read",
      "webhooks.manage",
      "offline_access",
    ]);
    expect(app.refreshToken).toBeDefined();
    const path = "standing-chain-narrowed";
    const created = await clientFor(app.token).createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);

    // The witness: the subscription delivers a task before the narrowing.
    const before = await working.createItem(
      createTask({ properties: { title: "standing-chain-task-before" } }),
    );
    expect(before.ok, JSON.stringify(before.error)).toBe(true);
    await receiver.waitFor(
      (delivery) =>
        delivery.path === `/hook/${path}` &&
        delivery.body.includes(before.data.item.id),
      signal,
    );

    const narrowed = await refresh(
      app.clientId,
      app.refreshToken!,
      "core.note:read webhooks.manage",
    );
    expect(narrowed.scope.split(" ")).not.toContain("core.task:read");

    // The task first, then the note. The note arriving says the task was not
    // merely still on its way.
    const task = await working.createItem(
      createTask({ properties: { title: "standing-chain-task-after" } }),
    );
    const note = await working.createItem(
      createNote({ properties: { body: "standing-chain-note-after" } }),
    );
    expect(task.ok, JSON.stringify(task.error)).toBe(true);
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    await receiver.waitFor(
      (delivery) =>
        delivery.path === `/hook/${path}` &&
        delivery.body.includes(note.data.item.id),
      signal,
    );
    const sent = receiver.received.filter(
      (delivery) => delivery.path === `/hook/${path}`,
    );
    expect(
      sent.some((delivery) => delivery.body.includes(task.data.item.id)),
    ).toBe(false);
  }, 180_000);

  it("delivers a webhook no more than the token that last saved it could read", async ({
    signal,
  }) => {
    const app = await approvedApp(server, [
      "core.note:read",
      "core.task:read",
      "webhooks.manage",
      "offline_access",
    ]);
    expect(app.refreshToken).toBeDefined();
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken!,
      "core.note:read webhooks.manage",
    );
    expect(narrowed.scope.split(" ")).not.toContain("core.task:read");
    const path = "standing-saved-narrow";
    const created = await clientFor(narrowed.accessToken).createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);

    // The witness: the chain's newest token and the grant both read tasks.
    const widened = await refresh(app.clientId, narrowed.refreshToken);
    expect(widened.scope.split(" ")).toContain("core.task:read");

    await expectNoTask(path, "saved-narrow", signal);
  }, 180_000);

  it("delivers a webhook what a wider token of its chain may read once that token saves it", async ({
    signal,
  }) => {
    const app = await approvedApp(server, [
      "core.note:read",
      "core.task:read",
      "webhooks.manage",
      "offline_access",
    ]);
    expect(app.refreshToken).toBeDefined();
    const narrowed = await refresh(
      app.clientId,
      app.refreshToken!,
      "core.note:read webhooks.manage",
    );
    const path = "standing-saved-wide";
    const created = await clientFor(narrowed.accessToken).createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const widened = await refresh(app.clientId, narrowed.refreshToken);
    expect(widened.scope.split(" ")).toContain("core.task:read");

    const saved = await clientFor(widened.accessToken).updateWebhook(
      created.data.id,
      { events: ["item.created"] },
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    await expectTask(path, "saved-wide", signal);
  }, 180_000);

  it("moves a webhook to the refresh chain of the token that saves it", async ({
    signal,
  }) => {
    const scope =
      "core.note:read core.task:read webhooks.manage offline_access";
    const app = await registerApp(server, scope);
    const first = await connect(server, origin, cookie, app, scope);
    const second = await connect(server, origin, cookie, app, scope);
    expect(first.refresh_token).toBeTruthy();
    expect(second.refresh_token).toBeTruthy();
    const path = "standing-moved";
    const created = await clientFor(first.access_token!).createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const saved = await clientFor(second.access_token!).updateWebhook(
      created.data.id,
      { events: ["item.created"] },
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);

    // The chain that created it no longer bounds it.
    const firstNarrowed = await refresh(
      app.clientId,
      first.refresh_token!,
      "core.note:read webhooks.manage",
    );
    expect(firstNarrowed.scope.split(" ")).not.toContain("core.task:read");
    await expectTask(path, "moved-first", signal);

    // The chain that saved it does.
    const secondNarrowed = await refresh(
      app.clientId,
      second.refresh_token!,
      "core.note:read webhooks.manage",
    );
    expect(secondNarrowed.scope.split(" ")).not.toContain("core.task:read");
    await expectNoTask(path, "moved-second", signal);
  }, 180_000);

  it("delivers a webhook only what its grant allows once the owner narrows the grant", async ({
    signal,
  }) => {
    const app = await approvedApp(server, [
      "core.note:read",
      "core.task:read",
      "webhooks.manage",
      "offline_access",
    ]);
    const path = "standing-grant-narrowed";
    const created = await clientFor(app.token).createWebhook({
      url: receiver.hookUrl(path),
      events: ["item.created"],
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    // The witness: the subscription delivers a task before the narrowing.
    await expectTask(path, "grant-before", signal);

    const grant = await grantOf(app.clientId);
    const narrowed = await controlRequest(
      server.controlSocket,
      `/grants/${grant.id}`,
      {
        method: "PATCH",
        body: {
          expected_scopes: grant.scopes,
          scopes: ["core.note:read", "webhooks.manage"],
        },
      },
    );
    expect(narrowed.status, JSON.stringify(narrowed.body)).toBe(200);
    await expectNoTask(path, "grant-after", signal);
  }, 180_000);

  // Last but one in the file: it moves the server's clock past every access
  // token the earlier cases were given.
  it(
    "delivers a webhook no more than a narrowing refresh allowed, after that token expires and is removed",
    {
      retry: 0,
      timeout: 180_000,
    },
    async ({ signal }) => {
      // retry: 0 because a failed try leaves the clock moved and the owner's session aged.
      const app = await approvedApp(server, [
        "core.note:read",
        "core.task:read",
        "webhooks.manage",
        "offline_access",
      ]);
      expect(app.refreshToken).toBeDefined();
      const path = "standing-narrowed-swept";
      const created = await clientFor(app.token).createWebhook({
        url: receiver.hookUrl(path),
        events: ["item.created"],
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
      // The witness: the subscription delivers a task before the narrowing.
      await expectTask(path, "swept-before", signal);

      const narrowed = await refresh(
        app.clientId,
        app.refreshToken!,
        "core.note:read webhooks.manage",
      );
      expect(narrowed.scope.split(" ")).not.toContain("core.task:read");
      await movedClock(server).advance(HOUR_MS + MINUTE_MS);
      const lapsed = await clientFor(narrowed.accessToken).listWebhooks();
      expect(lapsed.status, "the access token had not expired").toBe(401);
      await runJob(server, "credential-cleanup", signal);

      await expectNoTask(path, "swept-after", signal);
    },
  );

  // Last in the file: it moves the clock again.
  it(
    "goes on delivering to a webhook after its chain ends, while its grant stands",
    {
      retry: 0,
      timeout: 180_000,
    },
    async ({ signal }) => {
      // retry: 0 because a failed try leaves the clock moved and the owner's session aged.
      const app = await approvedApp(server, [
        "core.note:read",
        "webhooks.manage",
      ]);
      expect(app.refreshToken).toBeUndefined();
      const path = "standing-chain-ended";
      const created = await clientFor(app.token).createWebhook({
        url: receiver.hookUrl(path),
        events: ["item.created"],
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);

      await movedClock(server).advance(2 * HOUR_MS);
      const lapsed = await clientFor(app.token).listWebhooks();
      expect(lapsed.status, "the access token had not expired").toBe(401);
      await runJob(server, "credential-cleanup", signal);

      const after = await working.createItem(
        createNote({ properties: { body: "standing-ended-after" } }),
      );
      expect(after.ok, JSON.stringify(after.error)).toBe(true);
      await receiver.waitFor(
        (delivery) =>
          delivery.path === `/hook/${path}` &&
          delivery.body.includes(after.data.item.id),
        signal,
      );
    },
  );
});
