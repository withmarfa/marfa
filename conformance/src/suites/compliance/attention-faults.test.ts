import { afterAll, beforeAll, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import type { SseEvent } from "../../utils/sse.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";
import { tuning } from "../../utils/tuning.js";
import { askUnread, readAnswer } from "../../utils/unread-answer.js";
import { pollUntil } from "../../utils/wait.js";
import {
  expectSignedBy,
  startReceiver,
  type Received,
  type Receiver,
} from "../../utils/webhook-receiver.js";
import { collectToSentinel } from "../../utils/sentinel.js";

// Boots a server of its own: the list is the instance's, and a fault fails writes for everyone.
let server: FreshServer;
let writer: string;
let note: string;

const DESCRIPTION =
  "The server met a fault it did not expect, and the request or job it was doing failed. If this keeps happening, report it to the Marfa project with the server's log from that time.";
const SENT_FROM_MEMORY = "An attention entry was sent from memory";
const DAY_MS = 86_400_000;

beforeAll(async () => {
  // The run's object store listens on loopback, which would stop a fixture
  // turning private addresses off; nothing here needs the store.
  server = await bootFreshServer("attention-faults", {
    MARFA_OBJECT_STORE_BUCKET: "",
    MARFA_OBJECT_STORE_ENDPOINT: "",
  });
  writer = (await mint({ type_permissions: { "core.note": "write" } })).key;
  note = (await writeNote()).id;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function mint(
  body: Record<string, unknown>,
  on: FreshServer = server,
): Promise<{ id: string; key: string }> {
  const answer = await controlRequest(on.controlSocket, "/keys", {
    method: "POST",
    body: { label: "faults", source: `faults-${randomUUID()}`, ...body },
  });
  expect(answer.status, JSON.stringify(answer.body)).toBe(201);
  return answer.body as unknown as { id: string; key: string };
}

async function writeNote(): Promise<{ id: string; status: number }> {
  const response = await fetch(`${server.apiUrl}/items`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${writer}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      type: "core.note",
      properties: { title: `note ${randomUUID()}` },
    }),
  });
  const status = response.status;
  if (status !== 201) return { id: "", status };
  const { item } = (await response.json()) as { item: { id: string } };
  return { id: item.id, status };
}

interface Concern {
  kind: string;
  reference: string;
  title: string;
  description: string;
}

async function faults(): Promise<Concern[]> {
  const listed = await controlRequest(server.controlSocket, "/attention");
  expect(listed.status).toBe(200);
  return (listed.body as unknown as { data: Concern[] }).data.filter(
    (entry) => entry.kind === "fault",
  );
}

async function failNote(): Promise<void> {
  await server.setFault("fail:audit=item.create");
  try {
    expect((await writeNote()).status).toBe(500);
  } finally {
    await server.clearFault("fail:audit");
  }
}

async function logLines(): Promise<Record<string, unknown>[]> {
  return (await server.output())
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as Record<string, unknown>);
}

const attentionTo = (events: SseEvent[], reference: string) =>
  events.filter(
    (event) =>
      event.event === "attention.raised" &&
      (event.data as { attention?: { reference?: string } }).attention
        ?.reference === reference,
  );

it(
  "lists a fault once for where it happened, with a fixed description, counting each time it happens",
  // The fault stays listed, so a second run would find nothing new to announce.
  { retry: 0 },
  async ({ signal }) => {
    const reader = await mint({
      permissions: ["instance.read"],
      type_permissions: { "core.note": "read" },
    });
    const reference = "database:POST /items";
    await withStreamAtCursor(
      server.apiUrl,
      reader.key,
      { signal },
      async (held) => {
        await failNote();
        const first = await collectUntil(
          held,
          (events) => attentionTo(events, reference).length > 0,
          "the fault's attention.raised",
          signal,
        );
        expect(attentionTo(first.events, reference)[0]!.data).toEqual({
          event_type: "attention.raised",
          attention: { kind: "fault", reference, description: DESCRIPTION },
          event_fingerprint: expect.stringMatching(/^[0-9a-f]{32}$/),
        });

        await failNote();
        expect(await faults()).toEqual([
          {
            kind: "fault",
            reference,
            title: "A database failure in POST /items, 2 times",
            description: DESCRIPTION,
          },
        ]);
        const sentinel = (await writeNote()).id;
        const rest = await collectToSentinel(held, sentinel, signal);
        expect(attentionTo(rest.events, reference)).toEqual([]);
      },
    );
  },
);

it("lists a fault met once an answer has begun, and logs it with its request's ID and route", async ({
  signal,
}) => {
  const large = 950_000;
  const ids: string[] = [];
  for (let at = 0; at < 20; at++) {
    const made = await fetch(`${server.apiUrl}/items`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${writer}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        type: "core.note",
        properties: { body: "a".repeat(large) },
      }),
    });
    expect(made.status).toBe(201);
    ids.push(((await made.json()) as { item: { id: string } }).item.id);
  }
  const path = "/items/bulk-get";
  const answer = await askUnread(server.apiUrl, "POST", path, writer, { ids });
  expect(answer.statusCode).toBe(200);
  answer.pause();
  await server.setFault("refuse:read");
  try {
    const { text, whole } = await readAnswer(answer);
    expect(whole).toBe(false);
    expect(text.length).toBeLessThan(ids.length * large);
  } finally {
    await server.clearFault("refuse:read");
  }
  const reference = `database:POST ${path}`;
  expect(await faults()).toContainEqual({
    kind: "fault",
    reference,
    title: expect.stringMatching(/ in POST \/items\/bulk-get, /),
    description: DESCRIPTION,
  });
  const logged = await pollUntil(
    "the log line of the fault",
    async () =>
      (await logLines()).find(
        (line) =>
          line.message === "Unhandled error" &&
          line.request_id === answer.headers["x-request-id"],
      ),
    signal,
  );
  expect(logged).toMatchObject({ level: "error", method: "POST", route: path });
}, 60_000);

async function subscribe(
  receiver: Receiver,
  label: string,
  permissions: string[],
  extra: Record<string, unknown> = {},
  on: FreshServer = server,
): Promise<{ key: { id: string; key: string }; id: string; secret: string }> {
  const key = await mint(
    {
      permissions,
      type_permissions: { "core.note": "read" },
      ...extra,
    },
    on,
  );
  const made = await fetch(`${on.apiUrl}/webhooks`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${key.key}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      url: receiver.hookUrl(label),
      events: ["attention.raised"],
    }),
  });
  expect(made.status, await made.clone().text()).toBe(201);
  const { id, secret } = (await made.json()) as { id: string; secret: string };
  return { key, id, secret };
}

function bodyOf(received: Received): Record<string, unknown> {
  return JSON.parse(received.body) as Record<string, unknown>;
}

const about = (reference: string, label: string) => (received: Received) =>
  received.path.endsWith(`/${label}`) &&
  (bodyOf(received).attention as { reference?: string } | undefined)
    ?.reference === reference;

async function sentFromMemory(
  reference: string,
  signal: AbortSignal,
): Promise<Record<string, unknown>> {
  return pollUntil(
    `the log line for ${reference} sent from memory`,
    async () =>
      (await logLines()).find(
        (line) =>
          line.message === SENT_FROM_MEMORY && line.reference === reference,
      ),
    signal,
  );
}

const ENTRY = ["event_type", "attention", "delivery_id", "delivered_at"];

let receiver: Receiver;
let good: Awaited<ReturnType<typeof subscribe>>;

it(
  "sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land",
  // The faults it makes stay listed, so a second run would find none new.
  { retry: 0 },
  async ({ signal }) => {
    receiver = await startReceiver();
    good = await subscribe(receiver, "good", [
      "instance.read",
      "webhooks.manage",
    ]);
    await subscribe(receiver, "unread", ["webhooks.manage"]);
    const revoked = await subscribe(receiver, "revoked", [
      "instance.read",
      "webhooks.manage",
    ]);
    const serverNow = Date.now() + server.clockOffsetMs;
    await subscribe(
      receiver,
      "expiring",
      ["instance.read", "webhooks.manage"],
      { expires_at: new Date(serverNow + 3_600_000).toISOString() },
    );

    // The witness: with the database working, the fault reaches each webhook
    // whose maker reads attention, from the log.
    const witnessed = "database:PATCH /keys/{id}";
    await server.setFault("fail:audit=key.update");
    try {
      const failed = await controlRequest(
        server.controlSocket,
        `/keys/${revoked.key.id}`,
        { method: "PATCH", body: { label: "renamed" } },
      );
      expect(failed.status).toBe(500);
    } finally {
      await server.clearFault("fail:audit");
    }
    for (const label of ["good", "revoked", "expiring"]) {
      const logged = await receiver.waitFor(about(witnessed, label), signal);
      expect(bodyOf(logged).event_id).toEqual(expect.any(String));
    }

    const gone = await controlRequest(
      server.controlSocket,
      `/keys/${revoked.key.id}`,
      { method: "DELETE" },
    );
    expect(gone.status).toBe(200);

    const fromMemory = "database:PATCH /items/{id}";
    await server.setFault("refuse:write");
    try {
      // No write lands from here, so only the clock at the attempt can tell
      // that the key has expired since the list was last read. A jump moves
      // the clock without the write an advance makes.
      const jumped = await controlRequest(
        server.controlSocket,
        "/_control/test/clock",
        { method: "POST", body: { jump_ms: 2 * 3_600_000 } },
      );
      expect(jumped.status, JSON.stringify(jumped.body)).toBe(200);
      const refused = await fetch(`${server.apiUrl}/items/${note}`, {
        method: "PATCH",
        headers: {
          authorization: `Bearer ${writer}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({ version: 1, properties: { title: "refused" } }),
      });
      expect(refused.status).toBe(500);

      expect((await faults()).map((entry) => entry.reference)).toContain(
        fromMemory,
      );
      const delivered = await receiver.waitFor(
        about(fromMemory, "good"),
        signal,
      );
      expectSignedBy(delivered, good.secret);
      expect(delivered.headers["x-marfa-event-type"]).toBe("attention.raised");
      const body = bodyOf(delivered);
      expect(Object.keys(body).sort()).toEqual([...ENTRY].sort());
      expect(body).toMatchObject({
        event_type: "attention.raised",
        attention: {
          kind: "fault",
          reference: fromMemory,
          description: DESCRIPTION,
        },
      });
      const line = await sentFromMemory(fromMemory, signal);
      expect(line.delivered).toBe(1);
    } finally {
      await server.clearFault("refuse:write");
    }

    // The log line came once every webhook was tried.
    for (const label of ["unread", "revoked", "expiring"]) {
      expect(receiver.received.filter(about(fromMemory, label)), label).toEqual(
        [],
      );
    }

    await faults();
    const sentinel = "database:POST /items/bulk";
    await server.setFault("fail:audit=items.bulk");
    try {
      const failed = await fetch(`${server.apiUrl}/items/bulk`, {
        method: "POST",
        headers: {
          authorization: `Bearer ${writer}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({
          mode: "upsert",
          atomic: true,
          items: [
            {
              type: "core.note",
              source_id: randomUUID(),
              properties: { title: "bulk" },
            },
          ],
        }),
      });
      expect(failed.status).toBe(500);
    } finally {
      await server.clearFault("fail:audit");
    }
    await receiver.waitFor(about(sentinel, "good"), signal);
    const told = receiver.received.filter(about(fromMemory, "good"));
    expect(told).toHaveLength(1);

    const listed = await fetch(
      `${server.apiUrl}/webhooks/${good.id}/deliveries`,
      { headers: { authorization: `Bearer ${good.key.key}` } },
    );
    expect(listed.status).toBe(200);
    const deliveries = ((await listed.json()) as { data: { id: string }[] })
      .data;
    expect(deliveries.length).toBeGreaterThan(0);
    expect(deliveries.map((delivery) => delivery.id)).not.toContain(
      bodyOf(told[0]!).delivery_id,
    );
  },
);

async function failAt(action: string, request: () => Promise<number>) {
  await server.setFault(`fail:audit=${action}`);
  try {
    expect(await request()).toBe(500);
  } finally {
    await server.clearFault("fail:audit");
  }
}

const configure = async () =>
  (
    await controlRequest(server.controlSocket, "/config", {
      method: "PATCH",
      body: { allow_private_addresses: true },
    })
  ).status;

const mintFails = async () =>
  (
    await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: { label: "faults", source: `faults-${randomUUID()}` },
    })
  ).status;

it(
  "sends a fault from memory when the commit of its announcement fails, and not again once writes land",
  // The faults it makes stay listed, so a second run would find none new.
  { retry: 0 },
  async ({ signal }) => {
    const reference = "database:POST /keys";
    await server.setFault("fail:commit=attention.check@always");
    try {
      await failAt("key.create", mintFails);
      const delivered = await receiver.waitFor(
        about(reference, "good"),
        signal,
      );
      expectSignedBy(delivered, good.secret);
      const body = bodyOf(delivered);
      expect(Object.keys(body).sort()).toEqual([...ENTRY].sort());
      expect(body.attention).toEqual({
        kind: "fault",
        reference,
        description: DESCRIPTION,
      });
      expect((await faults()).map((entry) => entry.reference)).toContain(
        reference,
      );
    } finally {
      await server.clearFault("fail:commit");
    }

    await faults();
    const sentinel = "database:PATCH /config";
    await failAt("config.update", configure);
    const logged = await receiver.waitFor(about(sentinel, "good"), signal);
    expect(bodyOf(logged).event_id).toEqual(expect.any(String));
    expect(receiver.received.filter(about(reference, "good"))).toHaveLength(1);
  },
);

it(
  "sends a fault from memory and once more from the log when the commit of its announcement fails but lands",
  // The faults it makes stay listed, so a second run would find none new.
  { retry: 0 },
  async ({ signal }) => {
    const reference = "database:POST /webhooks";
    await server.setFault("fail:commit-landed=attention.check@always");
    try {
      await failAt("webhook.create", async () => {
        const made = await fetch(`${server.apiUrl}/webhooks`, {
          method: "POST",
          headers: {
            authorization: `Bearer ${good.key.key}`,
            "content-type": "application/json",
          },
          body: JSON.stringify({
            url: receiver.hookUrl("never"),
            events: ["attention.raised"],
          }),
        });
        return made.status;
      });
      await pollUntil(
        "the fault from memory and from the log",
        async () =>
          receiver.received.filter(about(reference, "good")).length >= 2 ||
          undefined,
        signal,
      );
    } finally {
      await server.clearFault("fail:commit-landed");
    }
    const told = receiver.received.filter(about(reference, "good"));
    const fromLog = told.filter((received) => "event_id" in bodyOf(received));
    expect(fromLog).toHaveLength(1);
    for (const received of told) expectSignedBy(received, good.secret);

    await faults();
    const sentinel = "database:PATCH /webhooks/{id}";
    const held = await fetch(`${server.apiUrl}/webhooks/${good.id}`, {
      headers: { authorization: `Bearer ${good.key.key}` },
    });
    expect(held.status).toBe(200);
    const { version } = (await held.json()) as { version: number };
    await failAt("webhook.update", async () => {
      const changed = await fetch(`${server.apiUrl}/webhooks/${good.id}`, {
        method: "PATCH",
        headers: {
          authorization: `Bearer ${good.key.key}`,
          "content-type": "application/json",
        },
        body: JSON.stringify({ events: ["attention.raised"], version }),
      });
      return changed.status;
    });
    await receiver.waitFor(about(sentinel, "good"), signal);
    expect(receiver.received.filter(about(reference, "good"))).toHaveLength(2);
  },
);

it(
  "sends the health entry from memory while the database volume is full, and lists no fault for the refused write",
  // It leaves the disk entry recorded and its faults listed.
  { retry: 0 },
  async ({ signal }) => {
    const refused = "database:DELETE /items/{id}";
    const disk = "disk";
    const deleteNote = async () =>
      (
        await fetch(`${server.apiUrl}/items/${note}`, {
          method: "DELETE",
          headers: { authorization: `Bearer ${writer}` },
        })
      ).status;
    await server.setFault("free:database=0");
    try {
      await server.setFault("fail:commit-full=item.delete");
      try {
        expect(await deleteNote()).toBe(507);
      } finally {
        await server.clearFault("fail:commit-full");
      }
      await server.setFault("fail:commit-full=attention.check@always");
      try {
        const listed = await controlRequest(server.controlSocket, "/attention");
        expect(listed.status).toBe(200);
        const entries = (listed.body as unknown as { data: Concern[] }).data;
        expect(entries).toContainEqual(
          expect.objectContaining({ kind: "health", reference: disk }),
        );
        expect(entries.map((entry) => entry.reference)).not.toContain(refused);
        const delivered = await receiver.waitFor(
          (received: Received) =>
            received.path.endsWith("/good") &&
            (
              bodyOf(received).attention as {
                kind?: string;
                reference?: string;
              }
            )?.reference === disk,
          signal,
        );
        expectSignedBy(delivered, good.secret);
        expect(bodyOf(delivered)).toMatchObject({
          event_type: "attention.raised",
          attention: {
            kind: "health",
            reference: disk,
            description: "A part of the server is degraded or down.",
          },
        });
        expect("event_id" in bodyOf(delivered)).toBe(false);
      } finally {
        await server.clearFault("fail:commit-full");
      }

      // Writes land again while the disk is still short: the entry is
      // recorded and not announced. The witness: a fault at the same route
      // is listed, and is the sentinel.
      await controlRequest(server.controlSocket, "/attention");
      await failAt("item.delete", deleteNote);
      expect((await faults()).map((entry) => entry.reference)).toContain(
        refused,
      );
      await receiver.waitFor(about(refused, "good"), signal);
      const told = receiver.received.filter(
        (received) =>
          received.path.endsWith("/good") &&
          (bodyOf(received).attention as { kind?: string; reference?: string })
            ?.reference === disk,
      );
      expect(told).toHaveLength(1);
    } finally {
      await server.clearFault("free:database");
    }
  },
);

it(
  "sends the health entry the attention check finds from memory while every write fails, with nobody reading the list",
  // It leaves the disk entry recorded, so a second run would find nothing new.
  { retry: 0, timeout: 2 * FRESH_SERVER_TIMEOUT_MS },
  async ({ signal }) => {
    const disk = "disk";
    const own = await bootFreshServer("attention-check-failing-writes", {
      MARFA_OBJECT_STORE_BUCKET: "",
      MARFA_OBJECT_STORE_ENDPOINT: "",
      ...tuning("interval.attention-check=1000"),
    });
    const hook = await startReceiver();
    try {
      const heard = await subscribe(
        hook,
        "good",
        ["instance.read", "webhooks.manage"],
        {},
        own,
      );
      const writerKey = (
        await mint({ type_permissions: { "core.note": "write" } }, own)
      ).key;
      const toDisk = (received: Received) =>
        received.path.endsWith("/good") &&
        (bodyOf(received).attention as { reference?: string } | undefined)
          ?.reference === disk;

      // Every write fails first, so nothing can claim a job and the disk
      // entry is not yet there to be found by one that could.
      await own.setFault("refuse:write");
      try {
        await own.setFault("free:database=0");
        // Nothing reads the list, and no write lands: only the job can find it.
        const delivered = await hook.waitFor(toDisk, signal);
        expectSignedBy(delivered, heard.secret);
        expect(bodyOf(delivered)).toMatchObject({
          event_type: "attention.raised",
          attention: {
            kind: "health",
            reference: disk,
            description: "A part of the server is degraded or down.",
          },
        });
        expect("event_id" in bodyOf(delivered)).toBe(false);
        const refused = await fetch(`${own.apiUrl}/items`, {
          method: "POST",
          headers: {
            authorization: `Bearer ${writerKey}`,
            "content-type": "application/json",
          },
          body: JSON.stringify({
            type: "core.note",
            properties: { title: `note ${randomUUID()}` },
          }),
        });
        // The witness that writes failed while it was announced.
        expect(refused.status).toBe(500);
      } finally {
        await own.clearFault("refuse:write");
      }

      // Writes land again while the disk is still short: the entry is
      // listed, and not announced a second time. A fault of another route,
      // which the refused write above did not raise, is the sentinel, from
      // the log.
      await own.setFault("fail:audit=items.bulk");
      try {
        const failed = await fetch(`${own.apiUrl}/items/bulk`, {
          method: "POST",
          headers: {
            authorization: `Bearer ${writerKey}`,
            "content-type": "application/json",
          },
          body: JSON.stringify({
            mode: "upsert",
            atomic: true,
            items: [
              {
                type: "core.note",
                source_id: randomUUID(),
                properties: { title: "bulk" },
              },
            ],
          }),
        });
        expect(failed.status).toBe(500);
      } finally {
        await own.clearFault("fail:audit");
      }
      const sentinel = "database:POST /items/bulk";
      await hook.waitFor(
        (received) =>
          received.path.endsWith("/good") &&
          (bodyOf(received).attention as { reference?: string } | undefined)
            ?.reference === sentinel &&
          "event_id" in bodyOf(received),
        signal,
      );
      // The job also runs on its own each second, and a run asked for while
      // one is under way is refused.
      const ran = await pollUntil(
        "a run of the attention check",
        async () => {
          const asked = await controlRequest(
            own.controlSocket,
            "/housekeeping/attention-check/run",
            { method: "POST" },
          );
          return asked.status === 409 ? undefined : asked;
        },
        signal,
      );
      expect(ran.status, JSON.stringify(ran.body)).toBe(200);
      // A duplicate queued by that run would arrive before a fault raised
      // after it, so a fault of a third route settles the count.
      await own.setFault("fail:audit=config.update");
      try {
        const configured = await controlRequest(own.controlSocket, "/config", {
          method: "PATCH",
          body: { allow_private_addresses: true },
        });
        expect(configured.status).toBe(500);
      } finally {
        await own.clearFault("fail:audit");
      }
      const settled = "database:PATCH /config";
      await hook.waitFor(
        (received) =>
          received.path.endsWith("/good") &&
          (bodyOf(received).attention as { reference?: string } | undefined)
            ?.reference === settled &&
          "event_id" in bodyOf(received),
        signal,
      );
      expect(hook.received.filter(toDisk)).toHaveLength(1);
    } finally {
      await hook.close();
      await own.stop();
    }
  },
);

it(
  "signs a fault sent from memory with the secret a replacement committed before the writes failed",
  // The fault it makes stays listed, so a second run would find none new.
  { retry: 0 },
  async ({ signal }) => {
    const replaced = await subscribe(receiver, "replaced", [
      "instance.read",
      "webhooks.manage",
    ]);
    const replacement = await fetch(
      `${server.apiUrl}/webhooks/${replaced.id}/secret`,
      {
        method: "POST",
        headers: {
          authorization: `Bearer ${replaced.key.key}`,
          "content-type": "application/json",
        },
        body: "{}",
      },
    );
    expect(replacement.status, await replacement.clone().text()).toBe(200);
    const { secret } = (await replacement.json()) as { secret: string };
    expect(secret).not.toBe(replaced.secret);

    const reference = "database:DELETE /webhooks/{id}";
    await server.setFault("refuse:write");
    try {
      const refused = await fetch(`${server.apiUrl}/webhooks/${replaced.id}`, {
        method: "DELETE",
        headers: { authorization: `Bearer ${replaced.key.key}` },
      });
      expect(refused.status).toBe(500);
      const delivered = await receiver.waitFor(
        about(reference, "replaced"),
        signal,
      );
      expectSignedBy(delivered, secret);
      expect(
        (await sentFromMemory(reference, signal)).delivered,
      ).toBeGreaterThan(0);
    } finally {
      await server.clearFault("refuse:write");
    }
    const removed = await fetch(`${server.apiUrl}/webhooks/${replaced.id}`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${replaced.key.key}` },
    });
    expect(removed.status).toBe(200);
  },
);

it(
  "sends nothing from memory to a receiver whose address is not public",
  // A failed try leaves its fault listed, so a second run would find none new.
  { retry: 0 },
  async ({ signal }) => {
    const off = await controlRequest(server.controlSocket, "/config", {
      method: "PATCH",
      body: { allow_private_addresses: false },
    });
    expect(off.status, JSON.stringify(off.body)).toBe(200);
    const thrown = await mint({ type_permissions: { "core.note": "read" } });
    const reference = "database:DELETE /keys/{id}";
    try {
      await server.setFault("refuse:write");
      try {
        const refused = await controlRequest(
          server.controlSocket,
          `/keys/${thrown.id}`,
          { method: "DELETE" },
        );
        expect(refused.status).toBe(500);
        const line = await sentFromMemory(reference, signal);
        expect(line.delivered).toBe(0);
      } finally {
        await server.clearFault("refuse:write");
      }
      expect(receiver.received.filter(about(reference, "good"))).toEqual([]);
    } finally {
      const on = await controlRequest(server.controlSocket, "/config", {
        method: "PATCH",
        body: { allow_private_addresses: true },
      });
      expect(on.status, JSON.stringify(on.body)).toBe(200);
      await receiver.close();
    }
  },
);

it(
  "forgets a fault 24 hours after it last happened, and announces it again when it comes back",
  // It moves the clock, which a second run would start from.
  { retry: 0 },
  async ({ signal }) => {
    const reference = "database:POST /items";
    await failNote();
    expect((await faults()).map((entry) => entry.reference)).toContain(
      reference,
    );
    await server.advanceClock(DAY_MS + 60_000);
    expect((await faults()).map((entry) => entry.reference)).not.toContain(
      reference,
    );

    const reader = await mint({
      permissions: ["instance.read"],
      type_permissions: { "core.note": "read" },
    });
    await withStreamAtCursor(
      server.apiUrl,
      reader.key,
      { signal },
      async (held) => {
        await failNote();
        await collectUntil(
          held,
          (events) => attentionTo(events, reference).length > 0,
          "the fault's attention.raised once it came back",
          signal,
        );
      },
    );
    const back = (await faults()).find(
      (entry) => entry.reference === reference,
    );
    expect(back?.title).toBe("A database failure in POST /items, once");
  },
);

it("lists no fault after a restart", async () => {
  await failNote();
  expect((await faults()).length).toBeGreaterThan(0);
  await server.restart();
  expect(await faults()).toEqual([]);
});
