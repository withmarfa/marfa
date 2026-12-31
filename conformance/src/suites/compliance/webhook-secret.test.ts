import { createHmac, randomUUID } from "node:crypto";
import { readFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { attentionOf, expectPlainWords } from "../../utils/backups.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { callTool, connectMcp, toolResult } from "../../utils/mcp.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";
import { pollUntil } from "../../utils/wait.js";
import {
  expectSignedBy,
  startReceiver,
  type Received,
} from "../../utils/webhook-receiver.js";

/** A server of its own, as these set faults that would hold other deliveries. */
let server: FreshServer;
let ownerKey: string;
let makerKey: string;

const SECRET = /^[0-9a-f]{64}$/;
const CONNECTED = "hold:webhook:connected";
const RESPONSE = "hold:webhook:response";
const UNREAD =
  "The subscription's signing secret could not be read, so the event was not sent. Replace the secret to send again.";

async function mint(
  label: string,
  permissions: string[],
  maps: Record<string, Record<string, string>>,
): Promise<string> {
  const minted = await controlRequest(server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label,
      source: `webhook-secret-${label}`,
      permissions,
      ...maps,
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return (minted.body as { key: string }).key;
}

function as(apiKey: string): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey });
}

beforeAll(async () => {
  server = await bootFreshServer("webhook-secret");
  ownerKey = await mint(
    "owner",
    ["webhooks.manage", "keys.manage", "audit.read"],
    { type_permissions: { "*": "write" } },
  );
  makerKey = await mint("maker", ["webhooks.manage"], {
    type_permissions: { "*": "read" },
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function subscribe(url: string, key = makerKey) {
  const created = await as(key).createWebhook({
    url,
    events: ["item.created"],
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data;
}

async function replace(
  id: string,
  body: { secret?: string; version?: number } = {},
) {
  const replaced = await as(makerKey).replaceWebhookSecret(id, body);
  expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
  return replaced.data;
}

async function held(id: string) {
  const read = await as(makerKey).getWebhook(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data;
}

async function note(body: string): Promise<string> {
  const written = await as(ownerKey).createItem({
    type: "core.note",
    properties: { body },
  });
  expect(written.ok, JSON.stringify(written.error)).toBe(true);
  return written.data.item.id;
}

async function rows(id: string) {
  const listed = await as(makerKey).listWebhookDeliveries(id);
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data;
}

function signedBy(delivery: Received, secret: string): boolean {
  const [t, v1] = String(delivery.headers["x-marfa-signature"]).split(",");
  const signed = createHmac("sha256", secret)
    .update(`${t!.slice(2)}.${delivery.body}`)
    .digest("hex");
  return v1 === `v1=${signed}`;
}

async function entries(id: string) {
  const audit = await as(ownerKey).listAudit({ resource_id: id });
  expect(audit.ok, JSON.stringify(audit.error)).toBe(true);
  return audit.data.data;
}

async function remove(...ids: string[]): Promise<void> {
  for (const id of ids) await as(makerKey).deleteWebhook(id);
}

async function loseSettingsKey(): Promise<void> {
  await server.restart(() =>
    rmSync(join(dirname(server.sqlitePath), "marfa.settings.key")),
  );
}

async function failedUnsent(id: string, count: number, signal: AbortSignal) {
  return pollUntil(
    `${String(count)} deliveries to fail unsent`,
    async () => {
      const failed = (await rows(id)).filter((row) => row.error === UNREAD);
      return failed.length === count ? failed : undefined;
    },
    signal,
  );
}

describe("replacing a webhook's signing secret", () => {
  it("replaces the secret, answers the new one once and signs what is sent afterwards with it", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const hook = await subscribe(receiver.hookUrl("answers"));
    try {
      const replaced = await replace(hook.id);
      await expectMatchesSchema("POST", "/webhooks/{id}/secret", 200, replaced);
      expect(replaced.secret).toMatch(SECRET);
      expect(replaced.secret).not.toBe(hook.secret);
      expect((await held(hook.id)).secret).toBe(
        `****${replaced.secret.slice(-4)}`,
      );

      const id = await note("after the replacement");
      const sent = await receiver.waitFor((r) => r.body.includes(id), signal);
      expectSignedBy(sent, replaced.secret);
      expect(signedBy(sent, hook.secret)).toBe(false);
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("uses a secret the caller names, refuses one shorter than 32 characters and keeps the old one", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const hook = await subscribe(receiver.hookUrl("supplied"));
    try {
      const named = "n".repeat(32);
      const replaced = await replace(hook.id, { secret: named });
      expect(replaced.secret).toBe(named);
      expect(replaced.version).toBe(2);

      for (const secret of ["short", "", "x".repeat(31)]) {
        const refused = await as(makerKey).replaceWebhookSecret(hook.id, {
          secret,
        });
        expect(refused.status, secret).toBe(400);
        expect(refused.error?.error.code).toBe("validation_error");
      }
      expect((await held(hook.id)).version).toBe(2);
      expect((await replace(hook.id, { secret: named })).version).toBe(2);

      const id = await note("signed with the secret the caller named");
      expectSignedBy(
        await receiver.waitFor((r) => r.body.includes(id), signal),
        named,
      );
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("keeps the subscription's configuration, pending deliveries and history, inactive or not", async ({
    signal,
  }) => {
    const receiver = await startReceiver({ status: 503 });
    const created = await as(makerKey).createWebhook({
      url: receiver.hookUrl("keeps"),
      events: ["item.created", "item.updated"],
      type_filter: "core.note",
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const id = created.data.id;
    try {
      await note("pending across the replacement");
      await receiver.waitFor((r) => r.path === "/hook/keeps", signal);
      const configured = await held(id);
      const queued = await rows(id);
      expect(queued.map((row) => row.status)).toEqual(["pending"]);

      await replace(id);
      const after = await held(id);
      expect(after).toMatchObject({
        url: configured.url,
        events: configured.events,
        type_filter: "core.note",
        active: true,
      });
      expect((await rows(id)).map((row) => [row.id, row.status])).toEqual(
        queued.map((row) => [row.id, "pending"]),
      );

      const off = await as(makerKey).updateWebhook(id, { active: false });
      expect(off.ok, JSON.stringify(off.error)).toBe(true);
      const history = await rows(id);
      const replaced = await replace(id);
      expect(replaced.active).toBe(false);
      expect(await rows(id)).toEqual(history);
    } finally {
      await remove(id);
      await receiver.close();
    }
  });

  it("advances the version, refuses a stale one with 409 version_conflict and takes one that names none", async () => {
    const hook = await subscribe("http://receiver.invalid/versions");
    try {
      const second = await replace(hook.id, { version: 1 });
      expect(second.version).toBe(2);
      expect(second.updated_at > hook.updated_at).toBe(true);

      const before = await held(hook.id);
      const audited = await entries(hook.id);
      const stale = await as(makerKey).replaceWebhookSecret(hook.id, {
        version: 1,
      });
      expect(stale.status).toBe(409);
      expect(stale.error?.error.code).toBe("version_conflict");
      expect(stale.error?.error.details).toMatchObject({ version: 2 });
      expect(await held(hook.id)).toEqual(before);
      expect(await entries(hook.id)).toEqual(audited);

      for (const version of [0, 1.5, "2", null, 9007199254740992]) {
        const refused = await as(makerKey).rawRequest(
          `/webhooks/${hook.id}/secret`,
          { method: "POST", body: { version } },
        );
        expect(refused.status, String(version)).toBe(400);
        expect(refused.error?.error.code).toBe("validation_error");
      }
      expect((await replace(hook.id)).version).toBe(3);
      // JSON.stringify writes 3.0 as 3, so the number is written out.
      const written = await as(makerKey).rawRequest<{ version: number }>(
        `/webhooks/${hook.id}/secret`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: '{"version":3.0}',
        },
      );
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      expect(written.data.version).toBe(4);
    } finally {
      await remove(hook.id);
    }
  });

  it("lets only the subscription's maker replace its secret", async () => {
    const hook = await subscribe("http://receiver.invalid/maker");
    const app = await approvedApp(server, [
      "core.note:read",
      "webhooks.manage",
    ]);
    const apps = await subscribe("http://receiver.invalid/app", app.token);
    const other = await mint("other", ["webhooks.manage"], {
      type_permissions: { "*": "read" },
    });
    const without = await mint("without", ["keys.manage"], {
      type_permissions: { "*": "write" },
    });
    try {
      for (const id of [hook.id, apps.id]) {
        const unknown = await as(other).replaceWebhookSecret(id);
        expect(unknown.status).toBe(404);
        expect(unknown.error?.error.code).toBe("webhook_not_found");
        const owners = await as(ownerKey).replaceWebhookSecret(id);
        expect(owners.status).toBe(403);
        expect(owners.error?.error.code).toBe("forbidden");
        const unmanaged = await as(without).replaceWebhookSecret(id);
        expect(unmanaged.status).toBe(403);
        expect(unmanaged.error?.error.details).toMatchObject({
          required_scope: "webhooks.manage",
        });
        const local = await controlRequest(
          server.controlSocket,
          `/webhooks/${id}/secret`,
          { method: "POST", body: {} },
        );
        expect(local.status).toBe(401);
        const bare = await fetch(`${server.apiUrl}/webhooks/${id}/secret`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: "{}",
        });
        expect(bare.status).toBe(401);
      }
      expect((await held(hook.id)).version).toBe(1);
      expect((await replace(hook.id)).version).toBe(2);
      const own = await as(app.token).replaceWebhookSecret(apps.id);
      expect(own.status, JSON.stringify(own.error)).toBe(200);
      expect(own.data.version).toBe(2);
      const keys = await as(makerKey).replaceWebhookSecret(apps.id);
      expect(keys.status).toBe(404);
    } finally {
      await remove(hook.id);
      await as(app.token).deleteWebhook(apps.id);
    }
  });

  it("signs a request with a secret replaced before its check on the ready connection, and sends none under the old one", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const hook = await subscribe(receiver.hookUrl("connected"));
    try {
      await server.setFault(CONNECTED);
      let replaced;
      try {
        await note("replaced while its connection waits");
        await server.waitForHold(CONNECTED, signal);
        replaced = await replace(hook.id);
        expect(receiver.received).toEqual([]);
      } finally {
        await server.clearFault(CONNECTED);
      }
      expectSignedBy(
        await receiver.waitFor(() => true, signal),
        replaced.secret,
      );
      await pollUntil(
        "the delivery to settle",
        async () =>
          (await rows(hook.id))[0]?.status === "succeeded" ? true : undefined,
        signal,
      );
      expect(receiver.received).toHaveLength(1);
      expect((await rows(hook.id))[0]).toMatchObject({ attempt: 1 });
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("leaves a request already sent as it was signed, and signs its retry and a redelivery with the new secret", async ({
    signal,
  }) => {
    let status = 503;
    const receiver = await startReceiver({ status: () => status });
    const hook = await subscribe(receiver.hookUrl("sent"));
    try {
      await server.setFault(RESPONSE);
      let second;
      try {
        await note("replaced once it was sent");
        const first = await receiver.waitFor(() => true, signal);
        expectSignedBy(first, hook.secret);
        await server.waitForHold(RESPONSE, signal);
        second = await replace(hook.id);
        status = 400;
      } finally {
        await server.clearFault(RESPONSE);
      }
      const retry = await receiver.waitFor(
        (r) => r !== receiver.received[0],
        signal,
      );
      expectSignedBy(retry, second.secret);

      const failed = await pollUntil(
        "the delivery to be given up",
        async () =>
          (await rows(hook.id)).find((row) => row.status === "failed"),
        signal,
      );
      const third = await replace(hook.id);
      status = 200;
      const redelivered = await as(makerKey).rawRequest(
        `/webhooks/${hook.id}/deliveries/${failed.id}/redeliver`,
        { method: "POST" },
      );
      expect(redelivered.status).toBe(202);
      await pollUntil(
        "the redelivery",
        async () => (receiver.received.length >= 3 ? true : undefined),
        signal,
      );
      expectSignedBy(receiver.received[2]!, third.secret);
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("records the replacement in the audit log, with no secret there or in an event", async () => {
    const hook = await subscribe("http://receiver.invalid/audit");
    try {
      const { replaced, events } = await withStreamAtCursor(
        server.apiUrl,
        ownerKey,
        {},
        async (stream) => {
          const replaced = await replace(hook.id);
          const sentinel = await note("after the replacement");
          const { events } = await collectUntil(
            stream,
            (seen) =>
              seen.some((event) =>
                JSON.stringify(event.data).includes(sentinel),
              ),
            "the note written after the replacement",
          );
          return { replaced, events };
        },
      );
      const audit = await entries(hook.id);
      expect(audit.map((entry) => entry.action)).toContain(
        "webhook.secret.replace",
      );
      expect(
        audit.find((entry) => entry.action === "webhook.secret.replace"),
      ).toMatchObject({
        resource_type: "webhook",
        resource_id: hook.id,
      });
      for (const secret of [hook.secret, replaced.secret]) {
        expect(JSON.stringify(audit)).not.toContain(secret);
        expect(JSON.stringify(events)).not.toContain(secret);
      }
    } finally {
      await remove(hook.id);
    }
  });

  it("holds one secret after two replacements at once, and each answer names its version", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const hook = await subscribe(receiver.hookUrl("twice"));
    try {
      const both = await Promise.all([replace(hook.id), replace(hook.id)]);
      expect(both.map((answer) => answer.version).sort()).toEqual([2, 3]);
      expect(both[0].secret).not.toBe(both[1].secret);
      const holds = both.find((answer) => answer.version === 3)!;

      const id = await note("after both");
      expectSignedBy(
        await receiver.waitFor((r) => r.body.includes(id), signal),
        holds.secret,
      );
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("answers 404 for a replacement on a deleted subscription", async () => {
    const hook = await subscribe("http://receiver.invalid/gone");
    await remove(hook.id);
    const gone = await as(makerKey).replaceWebhookSecret(hook.id);
    expect(gone.status).toBe(404);
    expect(gone.error?.error.code).toBe("webhook_not_found");
  });
});

describe("a signing secret at rest", () => {
  it("writes no signing secret made or replaced over HTTP or MCP into the database file but sealed, where the webhook's URL is there as sent", async () => {
    const marker = randomUUID();
    const overHttp = await subscribe(`http://receiver.invalid/${marker}/http`);
    const admin = await connectMcp(
      server.apiUrl,
      makerKey,
      "2026-07-28",
      "/mcp/admin",
    );
    let overMcp: { id: string; secret: string } | undefined;
    try {
      const make = {
        action: "make",
        url: `http://receiver.invalid/${marker}/mcp`,
        events: ["item.created"],
      };
      const preview = toolResult(
        await callTool(admin, "marfa_manage_webhook", make),
      );
      overMcp = toolResult(
        await callTool(admin, "marfa_manage_webhook", {
          ...make,
          confirm: preview.confirm,
        }),
      ).webhook as { id: string; secret: string };
      const supplied = `supplied-${randomUUID()}`;
      await replace(overHttp.id, { secret: supplied });
      const replacedOverMcp = toolResult(
        await callTool(admin, "marfa_manage_webhook", {
          action: "replace_secret",
          id: overMcp.id,
        }),
      ).webhook as { secret: string };

      const stored = ["marfa.db", "marfa.db-wal"]
        .map((name) => {
          try {
            return readFileSync(
              join(dirname(server.sqlitePath), name),
              "latin1",
            );
          } catch {
            return "";
          }
        })
        .join("");
      // The witness: each webhook's row is in the files the search reads.
      expect(stored).toContain(`${marker}/http`);
      expect(stored).toContain(`${marker}/mcp`);
      const secrets = [
        overHttp.secret,
        supplied,
        overMcp.secret,
        replacedOverMcp.secret,
      ];
      for (const [index, secret] of secrets.entries()) {
        expect(stored.includes(secret), `secret ${String(index)}`).toBe(false);
      }
    } finally {
      await admin.close();
      await remove(overHttp.id, ...(overMcp ? [overMcp.id] : []));
    }
  });
});

describe("a signing secret that does not read", () => {
  it("fails each delivery unsent while the signing secret does not read, and sends it and the next event signed with the secret that replaces it", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const hook = await subscribe(receiver.hookUrl("unread"));
    try {
      // The witness: while the secret reads, an event is sent.
      const before = await note("sent while the secret reads");
      expectSignedBy(
        await receiver.waitFor((r) => r.body.includes(before), signal),
        hook.secret,
      );

      await loseSettingsKey();
      expect((await held(hook.id)).secret).toBe(`****${hook.secret.slice(-4)}`);
      const unsent = await note("not sent while the secret does not read");
      const [failed] = await failedUnsent(hook.id, 1, signal);
      expect(failed).toMatchObject({ status: "failed", attempt: 0 });
      expect(receiver.received.some((r) => r.body.includes(unsent))).toBe(
        false,
      );

      const replaced = await replace(hook.id);
      expectSignedBy(
        await receiver.waitFor((r) => r.body.includes(unsent), signal),
        replaced.secret,
      );
      await pollUntil(
        "the delivery sent again to settle",
        async () =>
          (await rows(hook.id)).find(
            (row) => row.id === failed!.id && row.status === "succeeded",
          ),
        signal,
      );
      const after = await note("sent once the secret is replaced");
      expectSignedBy(
        await receiver.waitFor((r) => r.body.includes(after), signal),
        replaced.secret,
      );
    } finally {
      await remove(hook.id);
      await receiver.close();
    }
  });

  it("puts back, oldest first, the deliveries an unread secret failed as far as the backlog allows once the secret is replaced, and none of a webhook turned off", async ({
    signal,
  }) => {
    const receiver = await startReceiver();
    const on = await subscribe(receiver.hookUrl("resent"));
    const off = await subscribe(receiver.hookUrl("off"));
    try {
      await loseSettingsKey();
      // The restart moves the server to another port.
      const operator = as(server.managementKey);
      const notes: string[] = [];
      for (const n of [1, 2, 3]) notes.push(await note(`unsent ${String(n)}`));
      // Deliveries are listed newest first.
      const failed = (await failedUnsent(on.id, 3, signal)).reverse();
      await failedUnsent(off.id, 3, signal);
      const turned = await as(makerKey).updateWebhook(off.id, {
        active: false,
      });
      expect(turned.ok, JSON.stringify(turned.error)).toBe(true);
      const offRows = await rows(off.id);

      const limited = await operator.patchConfig({
        webhook_backlog_deliveries: 2,
      });
      expect(limited.status, JSON.stringify(limited.error)).toBe(200);
      let replaced;
      try {
        replaced = await replace(on.id);
        await replace(off.id);
      } finally {
        const restored = await operator.patchConfig({
          webhook_backlog_deliveries: 10_000,
        });
        expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      }

      // The oldest two fill the backlog, so the newest stays as it was.
      const now = await rows(on.id);
      const [first, second, third] = failed.map((row) =>
        now.find((found) => found.id === row.id)!,
      );
      expect(third).toMatchObject({ status: "failed", error: UNREAD });
      for (const row of [first, second]) {
        expect(row!.status).not.toBe("failed");
      }
      for (const id of notes.slice(0, 2)) {
        expectSignedBy(
          await receiver.waitFor((r) => r.body.includes(id), signal),
          replaced.secret,
        );
      }
      await pollUntil(
        "the deliveries sent again to settle",
        async () => {
          const settled = await rows(on.id);
          return [first, second].every(
            (row) =>
              settled.find((found) => found.id === row!.id)?.status ===
              "succeeded",
          )
            ? true
            : undefined;
        },
        signal,
      );
      expect(receiver.received.some((r) => r.body.includes(notes[2]!))).toBe(
        false,
      );
      expect(await rows(off.id)).toEqual(offRows);
    } finally {
      await remove(on.id, off.id);
      await receiver.close();
    }
  });

  it("lists each active webhook whose signing secret does not read for its maker to replace, until it is replaced, turned off or deleted", async () => {
    const hooks = [
      await subscribe("http://receiver.invalid/listed-replaced"),
      await subscribe("http://receiver.invalid/listed-off"),
      await subscribe("http://receiver.invalid/listed-deleted"),
    ];
    const references = hooks.map((hook) => `webhooks/${hook.id}/secret`);
    const listed = async () =>
      (await attentionOf(server)).filter((concern) =>
        references.includes(concern.reference),
      );
    try {
      expect(await listed()).toEqual([]);
      await loseSettingsKey();

      const concerns = await listed();
      expect(concerns.map((concern) => concern.reference).sort()).toEqual(
        [...references].sort(),
      );
      for (const hook of hooks) {
        const concern = concerns.find(
          (found) => found.reference === `webhooks/${hook.id}/secret`,
        );
        expect(concern?.kind).toBe("setting");
        expect(concern?.description).toContain(hook.id);
        expectPlainWords(concern!);
      }

      await replace(hooks[0]!.id);
      const turned = await as(makerKey).updateWebhook(hooks[1]!.id, {
        active: false,
      });
      expect(turned.ok, JSON.stringify(turned.error)).toBe(true);
      await remove(hooks[2]!.id);
      expect(await listed()).toEqual([]);
    } finally {
      await remove(...hooks.map((hook) => hook.id));
    }
  });
});
