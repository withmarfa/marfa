import { describe, it, expect, afterEach, vi } from "vitest";
import { FolderDoor, type DoorCreate } from "../../device/folder-door.js";
import {
  SERVED_SOURCE,
  answers,
  edgeEvent,
  copyHeadRead,
  SCRIPTED_INSTANCE,
  copyItemEvent,
  refusal,
  copyReplay,
  MEDIA_FILE_TYPES,
  SCRIPTED_TYPES,
  wireEdge,
  type WireEdgeOptions,
  wireItem,
  writeAnswers,
} from "../../device/marfa-answers.js";
import type {
  DeviceUnderTest,
  DrainReport,
  Edit,
  QueuedWrite,
  SliceTier,
} from "../../device/protocol.js";
import {
  BUILT_FOR,
  type Answer,
  type Responder,
  type ScriptedServer,
  type SseFrame,
} from "../../device/scripted-server.js";
import { chmodSync, existsSync, readFileSync, rmSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import {
  KEY,
  acceptUploads,
  fileOf,
  hashOf,
  hydratedHarness,
  queuedEdit,
  scriptHydration,
  scriptWrites,
  startHarness,
} from "./harness.js";
import type { Harness } from "./harness.js";

/** A request that writes: not a read, nor the lookup a keyed create waits on
 *  (`queue-and-verdicts/keyed-create-lookup`). */
const isWrite = (request: { method: string; pathname: string }): boolean =>
  request.method !== "GET" && request.pathname !== "/items/lookup";

let harness: Harness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

/**
 * "A device holds a working copy and a queue."
 *
 * The queue is what makes a device usable when the server is not there, and
 * every rule in it guards a way of losing a write that nobody can see: a write
 * sent without the version it read, a retry that spends a key, a write sent
 * before the item it depends on, a queue cleared by a re-hydration. A queue
 * that drops a write reports nothing, because the caller was already told the
 * write was queued.
 */

/** An item the copy already holds, so an update has something to be based on. */
const HELD = { id: "01a00000-0000-7000-8000-00000000000a", version: 3 };

function held() {
  return {
    "core.note": [
      {
        item: {
          id: HELD.id,
          version: HELD.version,
          properties: { title: "held", body: "held" },
        },
      },
    ],
  };
}

/** An edge as the server answers one. */
function edgeRow(
  id: string,
  source: string,
  target: string,
  version: number,
  properties: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    id,
    from_id: source,
    to_id: target,
    edge_type: "references",
    properties,
    version,
    created_at: "2026-09-18T00:00:00.000Z",
    updated_at: "2026-09-18T00:00:00.000Z",
  };
}

/** A 200 body for a create, shaped as the server shapes one. */
function createdBody(id: string): unknown {
  const answer = answers.created(wireItem({ id }));
  if (answer.kind !== "json") throw new Error("a json answer has a body");
  return answer.body;
}

/** The queue, or a failure naming what the device said instead. */
async function queueOf(device: DeviceUnderTest): Promise<QueuedWrite[]> {
  const queued = await device.queue();
  expect(
    queued.ok,
    `the device refused to report its queue, so nothing below can say what it holds: ${JSON.stringify(queued)}`,
  ).toBe(true);
  if (!queued.ok) throw new Error("unreachable: the assertion above threw");
  return queued.value;
}

/** The ids of the items a POST carried, in the order they were sent. */
function creates(harness: Harness): string[] {
  return harness.server.requests
    .filter((request) => request.method === "POST")
    .map((request) => (JSON.parse(request.body) as { id: string }).id);
}

describe("the queue answers before there is anything in it", () => {
  it("reports an empty queue on a store that has never been written to", async () => {
    harness = await startHarness("queue-empty");

    // Answerable without a hydration, and this is the case that says so. A
    // caller asking what is outstanding is asking about what they queued,
    // not about the copy: a device that made them hydrate first would
    // refuse the question at the moment it matters most, which is when the
    // server cannot be reached. The store is made and never hydrated, since
    // a path with no store at all is refused (`cli/command-no-store`).
    expect((await harness.device.status()).ok).toBe(true);
    const queued = await harness.device.queue();
    expect(
      queued.ok,
      `a device refused to report its queue, so a caller cannot find out what is outstanding: ${JSON.stringify(queued)}`,
    ).toBe(true);
    if (!queued.ok) return;
    expect(
      queued.value,
      "a store with no writes reported something queued, so the queue reports writes nobody asked for",
    ).toEqual([]);
  });
});

describe("the queue keeps its order", () => {
  it("sends queued writes in the order they were queued", async () => {
    harness = await hydratedHarness("queue-order", { items: held() });
    const first = await harness.device.create({
      type: "core.note",
      properties: { title: "first", body: "first" },
    });
    const second = await harness.device.create({
      type: "core.note",
      properties: { title: "second", body: "second" },
    });
    expect(first.ok && second.ok).toBe(true);
    if (!first.ok || !second.ok) return;

    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: first.value.item_id ?? "a" })),
        answers.updated(wireItem({ id: second.value.item_id ?? "b" })),
      ],
      create: [
        answers.created(wireItem({ id: first.value.item_id ?? "a" })),
        answers.created(wireItem({ id: second.value.item_id ?? "b" })),
      ],
    });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;

    const sent = creates(harness);
    // The control on the assertion below: an order is not an order if only
    // one request went.
    expect(
      sent.length,
      "the drain sent fewer requests than the queue held, so the order below is the order of whatever happened to go",
    ).toBe(2);
    expect(
      sent,
      "the drain sent the two creates in an order other than the one they were queued in, so a caller cannot reason about what reaches the server first",
    ).toEqual([first.value.item_id, second.value.item_id]);
  });

  it("keeps the queue across a restart", async () => {
    harness = await hydratedHarness("queue-restart", { items: held() });
    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "survives", body: "survives" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(queued.value.idempotency_key).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/,
    );

    // A second device over the same store file, which is what a restart is:
    // the process that queued the write is gone and the store is not.
    const restarted = harness.device.reopen();
    const after = await queueOf(restarted);
    expect(
      after.map((row) => row.id),
      "the queue was empty after the process that made it went, so a write a caller was told was queued is gone and nothing reports it",
    ).toEqual([queued.value.id]);
    expect(
      after[0]?.idempotency_key,
      "the key changed across the restart, so a retry would be written a second time rather than answered from the record",
    ).toBe(queued.value.idempotency_key);
  });
});

describe("every write names the version it read", () => {
  it("sends a null an update carries as its caller gave it", async () => {
    harness = await hydratedHarness("queue-null-sent", { items: held() });
    const queued = await harness.device.update(HELD.id, {
      properties: { title: "kept", notes: null },
      version: HELD.version,
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    const answered = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "kept", body: "held" },
    });
    scriptWrites(harness.server, {
      update: [answers.updated(answered)],
      read: [answers.updated(answered)],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const sent = harness.server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(
      JSON.parse(sent[0]?.body ?? "{}").properties,
      "the null the caller gave was dropped or changed before it was sent, so the server never judged it",
    ).toEqual({ title: "kept", notes: null });
  });

  it("refuses an update queued with no version", async () => {
    harness = await hydratedHarness("queue-version", { items: held() });
    const refused = await harness.device.update(HELD.id, {
      properties: { title: "no version" },
    });
    expect(
      refused.ok,
      "an update with no version was queued, though the server refuses one",
    ).toBe(false);
    // Refused before it is sent rather than by the server, so the rule does
    // not depend on a server that might not refuse.
    expect(
      harness.server.requests.filter((request) => request.method !== "GET"),
      "the device sent a version-less update to the server instead of refusing it, so the refusal rests on a server that might take it",
    ).toEqual([]);
    expect(
      await queueOf(harness.device),
      "a refused update was queued anyway, so a drain would send it later",
    ).toEqual([]);

    // **The witness for both absences above.** An empty queue and an empty
    // request log are what a device that queues nothing and sends nothing
    // also has, so neither assertion says anything on its own. The same
    // update with a version queues, and draining it puts a non-GET on the
    // server: both things the assertions above say did not happen are
    // producible on this harness, in this case.
    const accepted = await harness.device.update(HELD.id, {
      properties: { title: "with version" },
      version: HELD.version,
    });
    expect(
      accepted.ok,
      "the same update with a version was refused too, so the refusal above is the door rather than the missing version",
    ).toBe(true);
    expect((await queueOf(harness.device)).length).toBe(1);

    scriptWrites(harness.server, {
      read: [answers.updated(wireItem({ id: HELD.id, version: 4 }))],
      update: [answers.updated(wireItem({ id: HELD.id, version: 4 }))],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    expect(
      harness.server.requests.filter((request) => request.method !== "GET")
        .length,
      "a queued update did not reach the server either, so the empty request log above says nothing about the refusal",
    ).toBe(1);
  });

  it("sends a create with the version it was based on", async () => {
    harness = await hydratedHarness("queue-create-version", { items: held() });
    const withVersion = await harness.device.create({
      type: "core.note",
      properties: { title: "conditional", body: "conditional" },
      source: "folder",
      sourceId: "note.md",
      version: 7,
    });
    const without = await harness.device.create({
      type: "core.note",
      properties: { title: "plain", body: "plain" },
    });
    expect(withVersion.ok && without.ok).toBe(true);
    if (!withVersion.ok || !without.ok) return;
    expect(
      withVersion.value.base_version,
      "the create dropped the version it was based on, so the server cannot make it conditional and a stale machine overwrites newer content",
    ).toBe(7);

    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: withVersion.value.item_id ?? "a" })),
        answers.updated(wireItem({ id: without.value.item_id ?? "b" })),
      ],
      create: [
        answers.created(wireItem({ id: withVersion.value.item_id ?? "a" })),
        answers.created(wireItem({ id: without.value.item_id ?? "b" })),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);

    const bodies = harness.server.requests
      .filter((request) => request.method === "POST" && isWrite(request))
      .map((request) => JSON.parse(request.body) as { version?: number });
    expect(
      bodies[0]?.version,
      "the version reached the queue and not the wire, so the server was never asked to make the create conditional",
    ).toBe(7);
    // The other arm, and it is the one that says the field is carried rather
    // than always present: a create with no version must send none, because
    // a version the device invented would be a version it minted.
    expect(
      "version" in (bodies[1] ?? {}),
      "a create nobody gave a version to carried one anyway, which is a version the device minted",
    ).toBe(false);
  });

  it("refuses an update on a version the copy does not hold, queueing nothing", async () => {
    harness = await hydratedHarness("queue-version-held", { items: held() });
    for (const [version, asRead] of [
      [HELD.version + 1, false],
      [HELD.version - 1, false],
      [0, true],
      [HELD.version + 1, true],
    ] as const) {
      const refused = await harness.device.update(HELD.id, {
        properties: { title: "not read" },
        version,
        ...(asRead ? { asRead } : {}),
      });
      expect(
        refused.ok ? "queued" : refused.refusal.code,
        `an update on version ${String(version)}${asRead ? " said to be read" : ""} was not refused as invalid, though the copy holds version ${String(HELD.version)}`,
      ).toBe("invalid");
    }
    expect(
      await queueOf(harness.device),
      "a refused update was queued anyway",
    ).toEqual([]);
    const shown = await harness.device.get(HELD.id);
    expect(
      shown.ok && shown.value.properties.title,
      "a refused update changed the copy",
    ).toBe("held");

    // The witness: the same update on the version the copy holds queues.
    const queued = await harness.device.update(HELD.id, {
      properties: { title: "read" },
      version: HELD.version,
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    expect((await queueOf(harness.device)).length).toBe(1);
  });

  it("refuses unsent a delete whose version no answer confirmed", async () => {
    harness = await hydratedHarness("queue-delete-unconfirmed", {
      items: held(),
    });
    const { device, server } = harness;
    // Two creates of this device's own, each deleted before any drain, so
    // each delete carries the version 0 an unanswered create holds.
    const repeated = await device.create({
      type: "core.note",
      properties: { title: "taken long ago", body: "taken long ago" },
    });
    const fresh = await device.create({
      type: "core.note",
      properties: { title: "fresh", body: "fresh" },
    });
    expect(repeated.ok && fresh.ok).toBe(true);
    if (!repeated.ok || !fresh.ok) return;
    const repeatedId = repeated.value.item_id ?? "r";
    const freshId = fresh.value.item_id ?? "f";
    const deletes = [
      await device.deleteItem(repeatedId),
      await device.deleteItem(freshId),
    ];
    for (const deleted of deletes) {
      expect(deleted.ok, JSON.stringify(deleted)).toBe(true);
    }
    if (!deletes[0]?.ok || !deletes[1]?.ok) return;
    expect(
      deletes.map((deleted) => deleted.ok && deleted.value.base_version),
    ).toEqual([0, 0]);

    // The server took the first create long ago and another device has
    // edited the item since, so it answers the create as a repeat, with the
    // item as it stands. The second is new to it.
    const door = new FolderDoor([]);
    door.create({
      id: repeatedId,
      type: "core.note",
      properties: { title: "taken long ago", body: "taken long ago" },
    });
    door.update(repeatedId, {
      properties: { title: "edited elsewhere" },
      version: 1,
    });
    scriptWrites(server, {
      create: [
        (request) => door.create(JSON.parse(request.body) as DoorCreate).answer,
      ],
      read: [(request) => door.read(request.pathname.split("/").at(-1) ?? "")],
    });
    server.answer("DELETE", /^\/items\/[^/]+$/, (request) => {
      door.trash(request.pathname.split("/").at(-1) ?? "");
      return writeAnswers.ok();
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;

    const verdictOf = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id);
    expect(
      [
        verdictOf(repeated.value.id)?.verdict,
        verdictOf(repeated.value.id)?.replayed,
      ],
      "the first create was not answered as a repeat, so nothing below is about a delete no answer confirmed",
    ).toEqual(["accepted", true]);
    expect(
      verdictOf(deletes[0].value.id)?.verdict,
      "a delete whose only version was the placeholder of an unanswered create was sent, though no answer confirmed the content it was made against",
    ).toBe("refused");
    expect(verdictOf(deletes[0].value.id)?.reason).toContain(
      "no confirmed server version",
    );
    const deleted = server.requests
      .filter((request) => request.method === "DELETE")
      .map((request) => request.pathname);
    expect(
      deleted,
      "the unconfirmed delete went to the server, which would put an item another device had edited in the bin",
    ).not.toContain(`/items/${repeatedId}`);
    // The witness: the delete of the create the server answered for the
    // first time went, on the version that create made.
    expect(verdictOf(deletes[1].value.id)?.verdict).toBe("accepted");
    expect(deleted).toEqual([`/items/${freshId}`]);
    expect(
      server.requests
        .find((request) => request.method === "DELETE")
        ?.query.get("version"),
    ).toBe("1");
  });

  /**
   * A keyed create, deleted before any drain, for a key the copy holds an item
   * under, so the create names no tier. The server answers it with that item,
   * as another writer has since left it: `answered`, a plain `200` upsert, and
   * a keyed create sends no id to say the item was not made here. Answers
   * whether the delete went to the server and the verdict it reached, beside a
   * plain create deleted the same way, which went.
   */
  async function deleteBehindKeyedCreate(
    label: string,
    answered: Record<string, unknown>,
    heldVersion: number,
  ): Promise<{
    sent: string[];
    verdict: string | null | undefined;
    reason: string | null | undefined;
    control: string | null | undefined;
  }> {
    harness = await hydratedHarness(label, {
      items: {
        "core.note": [
          ...held()["core.note"],
          {
            item: {
              id: String(answered.id),
              version: heldVersion,
              source: SERVED_SOURCE,
              source_id: "keyed.md",
              properties: { title: "held", body: "held" },
            },
          },
        ],
      },
    });
    const { device, server } = harness;
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: "keyed.md",
      properties: { title: "mine", body: "mine" },
    });
    const control = await device.create({
      type: "core.note",
      properties: { title: "control", body: "control" },
    });
    expect(keyed.ok && control.ok).toBe(true);
    if (!keyed.ok || !control.ok) throw new Error("the creates were refused");
    const keyedDelete = await device.deleteItem(keyed.value.item_id ?? "k");
    const controlDelete = await device.deleteItem(control.value.item_id ?? "c");
    expect(keyedDelete.ok && controlDelete.ok).toBe(true);
    if (!keyedDelete.ok || !controlDelete.ok) {
      throw new Error("the deletes were refused");
    }
    expect(
      keyedDelete.value.base_version,
      "the delete was not queued on the placeholder version of an unanswered create, so nothing below is about a delete behind a create",
    ).toBe(0);

    const door = new FolderDoor([]);
    scriptWrites(server, {
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as DoorCreate;
          return sent.source_id === undefined
            ? door.create(sent).answer
            : answers.upserted(answered);
        },
      ],
      read: [
        (request) => {
          const id = request.pathname.split("/").at(-1) ?? "";
          return id === answered.id ? answers.updated(answered) : door.read(id);
        },
      ],
    });
    server.answer("DELETE", /^\/items\/[^/]+$/, writeAnswers.ok());
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) throw new Error(drained.refusal.raw);

    const sentTo = server.requests
      .filter((request) => request.method === "DELETE")
      .map((request) => request.pathname);
    expect(
      sentTo.includes(`/items/${control.value.item_id ?? "c"}`),
      "the delete of a plain create was not sent, so nothing below is about which deletes go",
    ).toBe(true);
    const verdictOf = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id);
    expect(
      verdictOf(keyed.value.id)?.verdict,
      "the keyed create was not accepted onto the item it named, so nothing below is about a delete behind a create that landed on another writer's item",
    ).toBe("accepted");
    return {
      sent: sentTo.filter((path) => path === `/items/${String(answered.id)}`),
      verdict: verdictOf(keyedDelete.value.id)?.verdict,
      reason: verdictOf(keyedDelete.value.id)?.reason,
      control: verdictOf(controlDelete.value.id)?.verdict,
    };
  }

  it("refuses unsent a delete behind a keyed create that merged onto another writer's item at version 3, though the item holds the properties the delete read", async () => {
    const id = "01a00000-0000-7000-8000-00000000000d";
    const outcome = await deleteBehindKeyedCreate(
      "queue-delete-merged-key",
      {
        ...wireItem({
          id,
          version: 3,
          source: SERVED_SOURCE,
          source_id: "keyed.md",
          properties: { title: "mine", body: "mine" },
        }),
        tier: "feed",
      },
      2,
    );
    expect(
      outcome.sent,
      "the delete went to the server, so an item another writer made, with a tier the person never saw, is in the bin",
    ).toEqual([]);
    expect(outcome.verdict).toBe("refused");
    expect(outcome.reason).toContain("no confirmed server version");
    expect(outcome.control).toBe("accepted");
  });

  it("refuses unsent a delete behind a keyed create that landed unchanged on another writer's item at version 1, though the item holds the properties the delete read", async () => {
    const id = "01a00000-0000-7000-8000-00000000000e";
    const outcome = await deleteBehindKeyedCreate(
      "queue-delete-landed-key",
      {
        ...wireItem({
          id,
          version: 1,
          source: SERVED_SOURCE,
          source_id: "keyed.md",
          properties: { title: "mine", body: "mine" },
          created_at: "2026-01-01T00:00:00.000Z",
          occurred_at: "2026-03-01T00:00:00.000Z",
        }),
      },
      1,
    );
    expect(
      outcome.sent,
      "the delete went to the server, so an item another writer made, with a time the person never saw, is in the bin",
    ).toEqual([]);
    expect(outcome.verdict).toBe("refused");
    expect(outcome.reason).toContain("no confirmed server version");
    expect(outcome.control).toBe("accepted");
  });
});

describe("a write is answered once", () => {
  it("retries under the key it was queued with, and is answered from the record rather than written twice", async () => {
    harness = await hydratedHarness("queue-key", { items: held() });
    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "once", body: "once" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "a";
    expect(
      queued.value.idempotency_key,
      "the write was queued with no key, so the comparison below would hold however the attempts went",
    ).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);

    // The first attempt meets a 5xx, which retries and is not counted; the
    // second is answered from the server's record.
    scriptWrites(harness.server, {
      read: [answers.updated(wireItem({ id }))],
      create: [
        { kind: "json", status: 503, body: { error: { code: "unavailable" } } },
        {
          kind: "json",
          status: 200,
          body: createdBody(id),
          headers: { "Idempotency-Replayed": "true" },
        },
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const second = await harness.device.drain();
    expect(second.ok).toBe(true);
    if (!second.ok) return;

    const keys = harness.server.requests
      .filter((request) => request.method === "POST")
      .map((request) => request.headers["idempotency-key"]);
    expect(
      keys,
      "the two attempts went under different keys, so the server wrote the item twice and told the device it had succeeded both times",
    ).toEqual([queued.value.idempotency_key, queued.value.idempotency_key]);
    expect(
      second.value.verdicts[0]?.replayed,
      "the device did not report that the server answered from its record, so a caller cannot tell a write that landed now from one that had already landed",
    ).toBe(true);
  });

  it("clears the own time of an item whose create was sent and not yet answered to the creation time its answer names", async () => {
    harness = await hydratedHarness("queue-clear-sent", { items: held() });
    const own = "2020-01-01T00:00:00.000Z";
    const createdAt = "2026-01-01T00:00:00.000Z";
    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "timed", body: "timed" },
      occurredAt: own,
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "";

    let row = wireItem({
      id,
      occurred_at: own,
      created_at: createdAt,
      properties: { title: "timed", body: "timed" },
    });
    // A gateway's failure names no contract, so the device cannot know
    // whether the server made the item: the create stays sent.
    scriptWrites(harness.server, {
      create: [
        {
          kind: "json",
          status: 502,
          contract: null,
          body: null,
          raw: "bad gateway",
          headers: { "Content-Type": "text/html" },
        },
        () => answers.created(row),
      ],
      update: [
        (request) => {
          const edit = JSON.parse(request.body) as { occurred_at?: string };
          row = {
            ...row,
            version: (row.version as number) + 1,
            occurred_at: edit.occurred_at ?? row.occurred_at,
          };
          return answers.updated(row);
        },
      ],
      read: [() => answers.updated(row)],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const sent = harness.server.requests.filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    );
    expect(
      sent.map((request) => JSON.parse(request.body).occurred_at),
      "the create was not sent with its own time, so nothing below tests a time the server already holds",
    ).toEqual([own]);

    const version = await harness.device.get(id);
    expect(version.ok).toBe(true);
    if (!version.ok || version.value === null) return;
    const cleared = await harness.device.update(id, {
      properties: {},
      version: version.value.version,
      clearOccurredAt: true,
    });
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);

    const drained = await harness.device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);

    const edits = harness.server.requests
      .filter(
        (request) =>
          request.method === "PATCH" && request.pathname === `/items/${id}`,
      )
      .map(
        (request) =>
          (JSON.parse(request.body) as { occurred_at?: string }).occurred_at,
      )
      .filter((time) => time !== undefined);
    expect(
      edits,
      "one drain did not send the clear once, as the creation time the answer named",
    ).toEqual([createdAt]);
    const shown = await harness.device.get(id);
    expect(shown.ok && shown.value?.occurred_at).toBe(createdAt);
  });
});

describe("a write waits for what it depends on", () => {
  it("names in follows the write ahead that was refused, and none that was accepted", async () => {
    harness = await hydratedHarness("queue-follows-verdicts", {
      items: held(),
    });
    const { device, server } = harness;
    const atFour = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "first", body: "held" },
    });
    let refusing = false;
    scriptWrites(server, {
      update: [
        () =>
          refusing
            ? answers.validation("validation_error", "The edit is invalid")
            : answers.updated(atFour),
      ],
      read: [answers.updated(atFour)],
    });
    const first = await device.update(HELD.id, {
      properties: { title: "first" },
      version: HELD.version,
    });
    if (!first.ok) throw new Error(JSON.stringify(first));
    expect((await device.drain()).ok).toBe(true);
    const second = await device.update(HELD.id, {
      properties: { title: "second" },
      version: HELD.version + 1,
    });
    if (!second.ok) throw new Error(JSON.stringify(second));
    expect(
      second.value.follows,
      "a write followed one the server had already taken, which holds nothing",
    ).toBeNull();
    refusing = true;
    expect((await device.drain()).ok).toBe(true);
    const third = await device.update(HELD.id, {
      properties: { title: "third" },
      version: HELD.version + 1,
    });
    if (!third.ok) throw new Error(JSON.stringify(third));
    expect(
      third.value.follows,
      "a write did not follow the refused one ahead of it, which a release could send again",
    ).toBe(second.value.id);
  });

  it("holds a write whose create has not been answered", async () => {
    harness = await hydratedHarness("queue-depends", { items: held() });
    const created = await harness.device.create({
      type: "core.note",
      properties: { title: "parent", body: "parent" },
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const id = created.value.item_id ?? "a";

    // The local item lands at a version the server never mints, so an update
    // to it is an update to something the server has not seen.
    const edit = await harness.device.update(id, {
      properties: { title: "child" },
      version: 0,
    });
    expect(
      edit.ok,
      `an update to an item this copy holds was refused: ${JSON.stringify(edit)}`,
    ).toBe(true);
    if (!edit.ok) return;
    expect(
      edit.value.depends_on,
      "the update does not name the create it waits for, so a drain has nothing to hold it by and sends it to a server with no such item",
    ).toEqual([created.value.id]);

    // The create meets a network; the update must not go at all.
    scriptWrites(harness.server, { create: [{ kind: "drop" }] });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.held,
      "the drain sent a write whose create had not been answered, and the server has no such item to write it to",
    ).toBe(1);
    expect(
      harness.server.requests.some((request) => request.method === "PATCH"),
      "the update went to the server although the create it waits for was never answered",
    ).toBe(false);
    const waiting = (await queueOf(harness.device)).find(
      (row) => row.id === edit.value.id,
    );
    expect(
      waiting?.reason,
      "the held write does not say what it is waiting for, so a caller sees a stalled queue and no reason",
    ).toBe("awaiting_dependency");
  });

  it("waits for the creates of both ends of an edge it creates", async () => {
    harness = await hydratedHarness("queue-edge-depends", { items: held() });
    const { device, server } = harness;
    const source = await device.create({
      type: "core.note",
      properties: { title: "source", body: "source" },
    });
    const target = await device.create({
      type: "core.note",
      properties: { title: "target", body: "target" },
    });
    expect(source.ok && target.ok).toBe(true);
    if (!source.ok || !target.ok) return;
    const between = await device.createEdge({
      source: source.value.item_id ?? "s",
      target: target.value.item_id ?? "t",
      type: "references",
    });
    const toNew = await device.createEdge({
      source: HELD.id,
      target: target.value.item_id ?? "t",
      type: "references",
    });
    expect(between.ok && toNew.ok, JSON.stringify([between, toNew])).toBe(true);
    if (!between.ok || !toNew.ok) return;
    expect(
      between.value.depends_on,
      "an edge between two items this device created does not wait for both creates, so it can go to a server holding neither end",
    ).toEqual([source.value.id, target.value.id]);
    expect(
      toNew.value.depends_on,
      "an edge to an item this device created does not wait for that create",
    ).toEqual([target.value.id]);

    // The witness that the dependency holds it: neither edge goes while the
    // creates have no answer.
    scriptWrites(server, { create: [{ kind: "drop" }] });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(drained.value.held).toBe(2);
    expect(
      server.requests.filter((request) => request.pathname === "/edges"),
    ).toEqual([]);
  });
});

describe("what a drain sends and reports", () => {
  it("sends every update with the server asked to resolve", async () => {
    harness = await hydratedHarness("queue-conflict-auto", { items: held() });
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok).toBe(true);

    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
      update: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);

    const patch = harness.server.requests.find(
      (request) => request.method === "PATCH",
    );
    expect(
      patch,
      "no update reached the server, so there is nothing here to say how it was sent",
    ).toBeDefined();
    expect(
      patch?.query.get("conflict"),
      "the update went without asking the server to resolve, so a collision comes back as a refusal this device is forbidden to settle itself",
    ).toBe("auto");
  });

  it("sends a retype and a tier change as an edit", async () => {
    harness = await hydratedHarness("queue-retype", {
      items: held(),
      types: ["core.note", "core.bookmark"],
    });
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "now a bookmark" },
      version: HELD.version,
      type: "core.bookmark",
      tier: "feed",
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    // The copy shows the move before it is sent, as it shows any edit.
    const local = await harness.device.get(HELD.id);
    expect(local.ok && local.value.type).toBe("core.bookmark");

    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
            tier: "feed",
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
            tier: "feed",
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const patch = harness.server.requests.find(
      (request) => request.method === "PATCH",
    );
    const body = JSON.parse(patch?.body ?? "{}") as Record<string, unknown>;
    // A type without `retype` is a check the server refuses on a mismatch,
    // not a move, so the pair is what makes this a retype.
    expect(body.type).toBe("core.bookmark");
    expect(body.retype).toBe(true);
    expect(body.tier).toBe("feed");
    expect(body.version).toBe(HELD.version);
  });

  it("sends an edit's properties whole, and shows what it cleared", async () => {
    harness = await hydratedHarness("queue-replace", {
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              properties: { title: "held", body: "held", notes: "to clear" },
            },
          },
        ],
      },
    });
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "held", body: "rewritten" },
      version: HELD.version,
      replace: true,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    const local = await harness.device.get(HELD.id);
    expect(
      local.ok && local.value.properties,
      "the copy showed a property the edit leaves out, which the server will clear",
    ).toEqual({ title: "held", body: "rewritten" });

    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "held", body: "rewritten" },
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "held", body: "rewritten" },
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const patch = harness.server.requests.find(
      (request) => request.method === "PATCH",
    );
    const body = JSON.parse(patch?.body ?? "{}") as Record<string, unknown>;
    expect(
      body.properties_mode,
      "the edit went as a merge, so the property it leaves out stays on the server",
    ).toBe("replace");
    expect(body.properties).toEqual({ title: "held", body: "rewritten" });
  });

  it("keeps a whole edit's clear showing through a catch-up, and lays one said to be read earlier over as a merge", async () => {
    harness = await startHarness("queue-replace-catch-up");
    const { server, device } = harness;
    const row = (version: number, properties: Record<string, unknown>) =>
      wireItem({ id: HELD.id, version, properties });
    scriptHydration(server, {
      head: "10",
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              properties: { title: "held", body: "held", notes: "to clear" },
            },
          },
        ],
      },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent(
          "11",
          "item.updated",
          row(HELD.version + 1, {
            title: "held",
            body: "held",
            notes: "to clear",
            extra: "theirs",
          }),
        ),
      ]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const whole = await device.update(HELD.id, {
      properties: { title: "held", body: "rewritten" },
      version: HELD.version,
      replace: true,
    });
    expect(whole.ok, JSON.stringify(whole)).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const caught = await device.get(HELD.id);
    expect(
      caught.ok && caught.value.properties,
      "a catch-up put back the property a waiting whole edit clears, or hid the one another device added",
    ).toEqual({ title: "held", body: "rewritten", extra: "theirs" });

    // One said to be read at the version before records nothing it read, so
    // it cannot show what it clears.
    const read = await device.update(HELD.id, {
      properties: { title: "read earlier" },
      version: HELD.version,
      asRead: true,
      replace: true,
    });
    expect(read.ok, JSON.stringify(read)).toBe(true);
    const shown = await device.get(HELD.id);
    expect(
      shown.ok && shown.value.properties,
      "an edit said to be read earlier cleared, in the copy, properties it never read",
    ).toEqual({ title: "read earlier", body: "rewritten", extra: "theirs" });
  });

  it("moves a whole edit onto each answer ahead of it, keeping what each landed", async () => {
    harness = await hydratedHarness("queue-replace-moved-twice", {
      items: held(),
    });
    const edits = [
      { properties: { title: "t" } },
      { properties: { body: "b2" } },
      { properties: { title: "t", body: "b2", notes: "n" }, replace: true },
    ];
    for (const edit of edits) {
      const queued = await harness.device.update(HELD.id, {
        ...edit,
        version: HELD.version,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }
    const answer = (version: number, properties: Record<string, unknown>) =>
      answers.updated(wireItem({ id: HELD.id, version, properties }));
    scriptWrites(harness.server, {
      read: [
        answer(HELD.version + 1, { title: "t", body: "held" }),
        answer(HELD.version + 2, { title: "t", body: "b2" }),
        answer(HELD.version + 3, { title: "t", body: "b2", notes: "n" }),
      ],
      update: [
        answer(HELD.version + 1, { title: "t", body: "held" }),
        answer(HELD.version + 2, { title: "t", body: "b2" }),
        answer(HELD.version + 3, { title: "t", body: "b2", notes: "n" }),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const whole = harness.server.requests
      .filter((request) => request.method === "PATCH")
      .map((request) => JSON.parse(request.body) as Record<string, unknown>)
      .at(-1);
    expect(
      whole,
      "the whole edit, moved onto each answer in turn, put back what the edit ahead of it changed",
    ).toMatchObject({
      version: HELD.version + 2,
      properties_mode: "replace",
      properties: { title: "t", body: "b2", notes: "n" },
    });
  });

  it("lets an item go once its retype out of the slice is answered", async () => {
    harness = await hydratedHarness("queue-retype-out", { items: held() });
    const before = await harness.device.list();
    expect(before.ok, JSON.stringify(before)).toBe(true);
    expect(before.ok && before.value.map((item) => item.id)).toContain(HELD.id);
    expect(
      (
        await harness.device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const listed = await harness.device.list();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    expect(
      listed.ok ? listed.value.map((item) => item.id) : [],
      "the copy kept an item its own answered retype moved out of its slice",
    ).not.toContain(HELD.id);
  });

  it("holds an item moved within the slice to its answer", async () => {
    harness = await hydratedHarness("queue-retype-kept", {
      items: held(),
      types: ["core.note", "core.bookmark"],
    });
    expect(
      (
        await harness.device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
            properties: { title: "as the server holds it", body: "held" },
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
            properties: { title: "as the server holds it", body: "held" },
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const got = await harness.device.get(HELD.id);
    expect(
      got.ok && [got.value.type, got.value.version, got.value.properties.title],
    ).toEqual(["core.bookmark", HELD.version + 1, "as the server holds it"]);
  });

  it("holds a refused move to the item the server reads back", async () => {
    harness = await hydratedHarness("queue-retype-refused", {
      items: held(),
      types: ["core.note", "core.bookmark"],
    });
    expect(
      (
        await harness.device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(harness.server, {
      update: [refusal(400, "invalid_properties", "a bookmark needs a url")],
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version,
            properties: { title: "held", body: "held" },
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const got = await harness.device.get(HELD.id);
    expect(got.ok && got.value.type).toBe("core.note");
  });

  it("keeps showing a waiting move over the item a catch-up brings", async () => {
    harness = await startHarness("queue-retype-waits-over-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: held() });
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    expect(
      (await device.hydrate(["core.note", "core.bookmark"], "library")).ok,
    ).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
          tier: "feed",
        })
      ).ok,
    ).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const got = await device.get(HELD.id);
    expect(
      got.ok && [got.value.type, got.value.tier, got.value.properties.body],
      "the catch-up put the server's item back over a move still waiting",
    ).toEqual(["core.bookmark", "feed", "theirs"]);
  });

  it("keeps showing a move queued behind an edit once that edit is answered", async () => {
    harness = await hydratedHarness("queue-retype-waits-behind", {
      items: held(),
      types: ["core.note", "core.bookmark"],
    });
    const { device, server } = harness;
    expect(
      (
        await device.update(HELD.id, {
          properties: { body: "first" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "held", body: "first" },
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "held", body: "first" },
          }),
        ),
        refusal(503, "service_unavailable", "later"),
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    const got = await device.get(HELD.id);
    expect(got.ok && got.value.type).toBe("core.bookmark");
  });

  it("keeps an item held outside the slice when an edit to it is answered", async () => {
    harness = await hydratedHarness("queue-edit-attachment", { items: held() });
    const { device, server } = harness;
    const attached = await device.attach(
      HELD.id,
      fileOf("scan.pdf", "%PDF a\n"),
    );
    expect(attached.ok, JSON.stringify(attached)).toBe(true);
    if (!attached.ok) return;
    const fileId = attached.value.item.item_id ?? "";
    acceptUploads(server);
    let fileRow: {
      id: string;
      type: string;
      properties: Record<string, unknown>;
    } = {
      id: "",
      type: "",
      properties: {},
    };
    let currentVersion = 1;
    scriptWrites(server, {
      read: [
        () =>
          answers.updated(wireItem({ ...fileRow, version: currentVersion })),
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as typeof fileRow;
          fileRow = {
            id: sent.id,
            type: sent.type,
            properties: sent.properties,
          };
          return answers.created(wireItem({ ...fileRow, version: 1 }));
        },
      ],
      edges: [edgeCreateDoor(server)],
      update: [
        () => {
          currentVersion = 2;
          fileRow = {
            ...fileRow,
            properties: { ...fileRow.properties, title: "renamed" },
          };
          return answers.updated(
            wireItem({ ...fileRow, version: currentVersion }),
          );
        },
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    // The witness: the attachment is held, outside the note slice, before
    // the edit.
    const before = await device.get(fileId);
    expect(before.ok, JSON.stringify(before)).toBe(true);
    expect(
      (
        await device.update(fileId, {
          properties: { title: "renamed" },
          version: 1,
        })
      ).ok,
    ).toBe(true);
    expect((await device.drain()).ok).toBe(true);
    const got = await device.get(fileId);
    expect(got.ok && got.value.properties.title).toBe("renamed");
    const to = await device.edgesTo(HELD.id);
    expect(to.ok && to.value.length).toBe(1);
  });

  it("blocks a move that collides with a write it did not read, keeping it", async () => {
    harness = await startHarness("queue-retype-collides");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: held() });
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    const hydrated = await device.hydrate(
      ["core.note", "core.bookmark"],
      "library",
    );
    expect(hydrated.ok, JSON.stringify(hydrated)).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: { body: "mine" },
          version: HELD.version,
          asRead: true,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      update: [refusal(409, "version_conflict", "a move is not resolved")],
    });
    const report = await device.drain();
    expect(
      report.ok && report.value.verdicts.map((v) => [v.verdict, v.reason]),
    ).toEqual([["blocked", "conflict_unresolved"]]);
    const got = await device.get(HELD.id);
    expect(
      got.ok && [got.value.type, got.value.properties.body],
      "the blocked move no longer shows on the item it still waits to move",
    ).toEqual(["core.bookmark", "mine"]);
  });

  it("does not put back an item a move answered ahead let go, when an edit behind it is refused", async () => {
    harness = await hydratedHarness("queue-retype-then-refused", {
      items: held(),
    });
    const { device, server } = harness;
    const before = await harness.device.list();
    expect(before.ok, JSON.stringify(before)).toBe(true);
    expect(before.ok && before.value.map((item) => item.id)).toContain(HELD.id);
    expect(
      (
        await device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: { title: "after" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    const moved = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      type: "core.bookmark",
    });
    scriptWrites(server, {
      update: [
        answers.updated(moved),
        refusal(400, "invalid_properties", "no"),
      ],
      read: [answers.updated(moved)],
    });
    const report = await device.drain();
    // The witness: the edit behind was refused and read back.
    expect(report.ok && report.value.verdicts.map((v) => v.verdict)).toEqual([
      "accepted",
      "refused",
    ]);
    const listed = await device.list();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    expect(listed.ok ? listed.value.map((item) => item.id) : []).not.toContain(
      HELD.id,
    );
  });

  it("does not put back an item a move answered ahead let go, when an edit behind it is answered", async () => {
    harness = await hydratedHarness("queue-retype-then-answered", {
      items: held(),
    });
    const { device, server } = harness;
    const before = await harness.device.list();
    expect(before.ok, JSON.stringify(before)).toBe(true);
    expect(before.ok && before.value.map((item) => item.id)).toContain(HELD.id);
    expect(
      (
        await device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: { title: "after" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 2,
            type: "core.bookmark",
            properties: { title: "after", body: "held" },
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 2,
            type: "core.bookmark",
            properties: { title: "after", body: "held" },
          }),
        ),
      ],
    });
    const report = await device.drain();
    // The witness: both were answered.
    expect(report.ok && report.value.verdicts.map((v) => v.verdict)).toEqual([
      "accepted",
      "accepted",
    ]);
    const listed = await device.list();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    expect(listed.ok ? listed.value.map((item) => item.id) : []).not.toContain(
      HELD.id,
    );
  });

  it("sends no tier naming the tier the item already has, and keeps an item held outside the slice", async () => {
    harness = await hydratedHarness("queue-same-tier-attachment", {
      items: held(),
    });
    const { device, server } = harness;
    const attached = await device.attach(
      HELD.id,
      fileOf("same-tier.pdf", "%PDF b\n"),
    );
    expect(attached.ok, JSON.stringify(attached)).toBe(true);
    if (!attached.ok) return;
    const fileId = attached.value.item.item_id ?? "";
    acceptUploads(server);
    let fileRow: {
      id: string;
      type: string;
      properties: Record<string, unknown>;
    } = { id: "", type: "", properties: {} };
    let currentVersion = 1;
    scriptWrites(server, {
      read: [
        () =>
          answers.updated(wireItem({ ...fileRow, version: currentVersion })),
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as typeof fileRow;
          fileRow = {
            id: sent.id,
            type: sent.type,
            properties: sent.properties,
          };
          return answers.created(wireItem({ ...fileRow, version: 1 }));
        },
      ],
      edges: [edgeCreateDoor(server)],
      update: [
        () => {
          currentVersion = 2;
          fileRow = {
            ...fileRow,
            properties: { ...fileRow.properties, title: "renamed" },
          };
          return answers.updated(
            wireItem({ ...fileRow, version: currentVersion }),
          );
        },
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    expect(
      (
        await device.update(fileId, {
          properties: { title: "renamed" },
          version: 1,
          tier: "library",
        })
      ).ok,
    ).toBe(true);
    expect((await device.drain()).ok).toBe(true);
    const patches = server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(patches).toHaveLength(1);
    const body = JSON.parse(patches[0]!.body) as Record<string, unknown>;
    expect(body.properties).toEqual({ title: "renamed" });
    expect("tier" in body).toBe(false);
    expect((await device.get(fileId)).ok).toBe(true);
  });

  it("keeps a pinned item its own answered move takes out of the slice", async () => {
    harness = await hydratedHarness("queue-retype-pinned", { items: held() });
    const { device, server } = harness;
    server.copyAnswer(
      "GET",
      `/items/${HELD.id}`,
      answers.updated(
        wireItem({
          id: HELD.id,
          version: HELD.version,
          properties: { title: "held", body: "held" },
        }),
      ),
      answers.updated(
        wireItem({
          id: HELD.id,
          version: HELD.version + 1,
          type: "core.bookmark",
        }),
      ),
    );
    expect((await device.pin(HELD.id)).ok).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    // The witness is `› lets an item go once its retype out of the slice is
    // answered`: the same move unpinned leaves the copy.
    const got = await device.get(HELD.id);
    expect(
      got.ok && [got.value.type, got.value.version],
      "a pinned item left the copy for an answered move out of the slice",
    ).toEqual(["core.bookmark", HELD.version + 1]);
  });

  it("keeps a pinned item outside the slice when its refused move is read back", async () => {
    harness = await hydratedHarness("queue-move-refused-pinned", {
      items: held(),
    });
    const { device, server } = harness;
    const settings = wireItem({
      id: "settings",
      type: "core.bookmark",
      version: 1,
    });
    server.copyAnswer("GET", "/items/settings", answers.updated(settings));
    expect((await device.pin("settings")).ok).toBe(true);
    expect(
      (
        await device.update("settings", {
          properties: {},
          version: 1,
          tier: "feed",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      update: [refusal(400, "invalid_properties", "not a feed item")],
    });
    // The witness is `› lets an item go once its retype out of the slice is
    // answered`: a move settled outside the slice lets an unpinned item go.
    expect((await device.drain()).ok).toBe(true);
    const got = await device.get("settings");
    expect(
      got.ok && got.value.tier,
      "a pinned item left the copy when its refused move was read back outside the slice",
    ).toBe("library");
  });

  /** A copy holding `parent-of` whole and the held item with a retype out
   *  of the slice waiting, its edges read before the drain. */
  async function moving(label: string): Promise<Harness> {
    const beneath = {
      id: "kept-beneath",
      from_id: HELD.id,
      to_id: "below",
      edge_type: "parent-of",
    };
    const drawn = { id: "drawn", from_id: HELD.id, to_id: "below" };
    const made = await startHarness(label);
    scriptHydration(made.server, {
      head: "1",
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              edges: {
                "parent-of": { data: [wireEdge(beneath)], next_cursor: null },
                references: { data: [wireEdge(drawn)], next_cursor: null },
              },
            },
          },
        ],
      },
      edges: { "parent-of": [beneath] },
    });
    const hydrated = await made.device.hydrate(["core.note"], "library", {
      edgeTypes: ["parent-of"],
    });
    expect(hydrated.ok, JSON.stringify(hydrated)).toBe(true);
    expect(
      (
        await made.device.update(HELD.id, {
          properties: {},
          version: HELD.version,
          type: "core.bookmark",
        })
      ).ok,
    ).toBe(true);
    // The witness: the item drew both edges before the drain.
    expect(await edgeIds(made.device)).toEqual(["drawn", "kept-beneath"]);
    return made;
  }

  async function edgeIds(device: DeviceUnderTest): Promise<string[]> {
    const edges = await device.edgesFrom(HELD.id);
    expect(edges.ok).toBe(true);
    return edges.ok ? edges.value.map((edge) => edge.id).sort() : [];
  }

  it("keeps the edges of a type held whole on an item its answered move lets go", async () => {
    harness = await moving("queue-move-answered-whole");
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            type: "core.bookmark",
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    expect((await harness.device.get(HELD.id)).ok).toBe(false);
    expect(
      await edgeIds(harness.device),
      "an answered move out of the slice took an edge of a type held whole with the item, or kept one of a type that is not",
    ).toEqual(["kept-beneath"]);
  });

  it("keeps the edges of a type held whole on an item its refused move, read back, lets go", async () => {
    harness = await moving("queue-move-refused-whole");
    scriptWrites(harness.server, {
      update: [refusal(400, "invalid_properties", "a bookmark needs a url")],
      // Another device moved the item out of the slice meanwhile.
      read: [
        answers.updated(
          wireItem({ id: HELD.id, version: HELD.version, tier: "feed" }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    expect((await harness.device.get(HELD.id)).ok).toBe(false);
    expect(
      await edgeIds(harness.device),
      "a refused move read back outside the slice took an edge of a type held whole with the item, or kept one of a type that is not",
    ).toEqual(["kept-beneath"]);
  });

  it("sends no retype naming the type the item already has", async () => {
    harness = await hydratedHarness("queue-retype-same", { items: held() });
    expect(
      (
        await harness.device.update(HELD.id, {
          properties: { title: "same type" },
          version: HELD.version,
          type: "core.note",
        })
      ).ok,
    ).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
      update: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const patches = harness.server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(patches).toHaveLength(1);
    const body = JSON.parse(patches[0]!.body) as Record<string, unknown>;
    expect(body.properties).toEqual({ title: "same type" });
    expect("retype" in body).toBe(false);
  });

  it("sends neither a retype nor a tier where the edit names neither", async () => {
    // The witness for the case above: the fields are the edit's, not ones
    // every update carries.
    harness = await hydratedHarness("queue-no-retype", { items: held() });
    expect(
      (
        await harness.device.update(HELD.id, {
          properties: { title: "still a note" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
      update: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const patches = harness.server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(patches).toHaveLength(1);
    const body = JSON.parse(patches[0]!.body) as Record<string, unknown>;
    expect(body.properties).toEqual({ title: "still a note" });
    expect("type" in body || "retype" in body || "tier" in body).toBe(false);
  });

  it("refuses a retype to a type the catalog does not hold, before queueing it", async () => {
    harness = await hydratedHarness("queue-retype-unknown", { items: held() });
    const edit = await harness.device.update(HELD.id, {
      properties: {},
      version: HELD.version,
      type: "core.nothing-registered",
    });
    expect(edit.ok).toBe(false);
    // The refusal is the catalog's, not the command line's: a binary that
    // cannot send a retype refuses the flag instead, which is a different
    // failure with the same `ok`.
    expect(edit.ok ? undefined : edit.refusal.code).toBe("unknown_type");
    const queue = await harness.device.queue();
    expect(queue.ok && queue.value.length).toBe(0);
  });

  it("reports a verdict for every write it sent", async () => {
    harness = await hydratedHarness("queue-report", { items: held() });
    const created = await harness.device.create({
      type: "core.note",
      properties: { title: "reported", body: "reported" },
    });
    const edited = await harness.device.update(HELD.id, {
      properties: { title: "reported too" },
      version: HELD.version,
    });
    expect(created.ok && edited.ok).toBe(true);
    if (!created.ok || !edited.ok) return;

    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: created.value.item_id ?? "a" })),
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
      create: [answers.created(wireItem({ id: created.value.item_id ?? "a" }))],
      update: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version + 1 })),
      ],
    });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;

    expect(
      drained.value.verdicts.map((verdict) => verdict.id),
      "the drain sent writes it did not report, so a caller running one cannot find out what became of them",
    ).toEqual([created.value.id, edited.value.id]);
    expect(
      drained.value.answered,
      "the count of what was answered disagrees with the verdicts reported beside it",
    ).toBe(2);
    for (const verdict of drained.value.verdicts) {
      expect(
        verdict.verdict,
        `a write the drain sent was reported with no verdict at all: ${JSON.stringify(verdict)}`,
      ).not.toBeNull();
    }
    // And the queue agrees with the report, because a caller reads one or
    // the other and they are two accounts of the same thing.
    const queue = await queueOf(harness.device);
    expect(
      queue.map((row) => row.verdict),
      "the queue and the drain's own report disagree about what became of the same writes",
    ).toEqual(drained.value.verdicts.map((verdict) => verdict.verdict));
  });

  it("names the edge in the verdict of an edge write", async () => {
    const EDGE = "01a00000-0000-7000-8000-0000000000e9";
    const TARGET = "01a00000-0000-7000-8000-00000000000b";
    harness = await hydratedHarness("queue-edge-verdict", {
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              edges: {
                references: {
                  data: [edgeRow(EDGE, HELD.id, TARGET, 1, { weight: 1 })],
                  next_cursor: null,
                },
              },
            },
          },
          { item: { id: TARGET, version: 1 } },
        ],
      },
    });
    const { device, server } = harness;
    const edited = queuedEdit(
      await device.updateEdge(EDGE, {
        properties: { weight: 2 },
        version: 1,
      }),
    );
    expect(edited.ok, JSON.stringify(edited)).toBe(true);
    if (!edited.ok) return;
    const answered = writeAnswers.edge(
      {
        id: EDGE,
        from_id: HELD.id,
        to_id: TARGET,
        version: 2,
        properties: { weight: 2 },
      },
      200,
    );
    server.answer("PATCH", `/edges/${EDGE}`, answered);
    server.copyAnswer("GET", `/edges/${EDGE}`, answered);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((verdict) => [
        verdict.id,
        verdict.kind,
        verdict.item_id,
        verdict.edge_id,
        verdict.verdict,
      ]),
      "the verdict of an edge write does not name the edge it was about, or its source",
    ).toEqual([[edited.value.id, "update_edge", HELD.id, EDGE, "accepted"]]);
  });
});

describe("a refused write's content is kept", () => {
  it("clears only the answered writes it is told to, and keeps every other answered write", async () => {
    harness = await hydratedHarness("queue-forget-named", { items: held() });
    const first = await harness.device.addTag(HELD.id, "one");
    const second = await harness.device.addTag(HELD.id, "two");
    expect(first.ok && second.ok).toBe(true);
    if (!first.ok || !second.ok) return;
    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: HELD.id, version: HELD.version }), [
          "one",
          "two",
        ]),
      ],
      tags: [writeAnswers.tags(["one"]), writeAnswers.tags(["one", "two"])],
    });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(drained.value.verdicts.map((verdict) => verdict.verdict)).toEqual([
      "accepted",
      "accepted",
    ]);
    // Queued after the drain, so the server has not answered it.
    const waiting = await harness.device.addTag(HELD.id, "three");
    expect(waiting.ok).toBe(true);
    if (!waiting.ok) return;

    const cleared = await harness.device.forget([
      first.value.id,
      waiting.value.id,
      "no-such-write",
    ]);
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);
    if (!cleared.ok) return;
    expect(
      cleared.value,
      "forgetting named writes counted a write that was not answered or not held, or kept the named answered one",
    ).toBe(1);
    expect((await queueOf(harness.device)).map((row) => row.id)).toEqual([
      second.value.id,
      waiting.value.id,
    ]);

    // The witness: forgetting every answered write takes the one kept above.
    const rest = await harness.device.forget();
    expect(rest.ok && rest.value, JSON.stringify(rest)).toBe(1);
    expect((await queueOf(harness.device)).map((row) => row.id)).toEqual([
      waiting.value.id,
    ]);
  });

  it("keeps a refused write's body through a clearing, until it is discarded by id", async () => {
    harness = await hydratedHarness("queue-kept", { items: held() });
    const edited = await harness.device.update(HELD.id, {
      properties: { title: "the words a person wrote" },
      version: HELD.version,
    });
    const tagged = await harness.device.addTag(HELD.id, "kept");
    expect(edited.ok && tagged.ok).toBe(true);
    if (!edited.ok || !tagged.ok) return;
    scriptWrites(harness.server, {
      update: [refusal(404, "item_not_found", "Item not found")],
      read: [answers.updated(wireItem({ id: HELD.id, version: HELD.version }))],
      tags: [writeAnswers.tags(["kept"])],
    });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(drained.value.verdicts.map((verdict) => verdict.verdict)).toEqual([
      "refused",
      "accepted",
    ]);

    const before = await queueOf(harness.device);
    expect(
      before.find((row) => row.id === edited.value.id)?.body,
      "the queue does not show the body a write carries, so a refused write's words cannot be read back from it",
    ).toMatchObject({ properties: { title: "the words a person wrote" } });

    const answered = await harness.device.discard(tagged.value.id);
    expect(answered.ok).toBe(true);
    if (answered.ok)
      expect(
        answered.value,
        "a discard took a write the server took, which is the clearing's to take",
      ).toBe(false);

    // The witness: clearing takes the answered item that carried nothing a
    // person would lose.
    const cleared = await harness.device.forget();
    expect(cleared.ok).toBe(true);
    if (!cleared.ok) return;
    expect(
      cleared.value,
      "clearing took the refused write's content with the answered items, so the words a person wrote are gone with nothing saying so",
    ).toBe(1);
    const after = await queueOf(harness.device);
    expect(after.map((row) => row.id)).toEqual([edited.value.id]);
    expect(after[0]?.body).toMatchObject({
      properties: { title: "the words a person wrote" },
    });

    const shownBefore = await harness.device.get(HELD.id);
    const discarded = await harness.device.discard(edited.value.id);
    expect(discarded.ok).toBe(true);
    if (discarded.ok) expect(discarded.value).toBe(true);
    expect(await queueOf(harness.device)).toEqual([]);
    expect(
      await harness.device.get(HELD.id),
      "the discard changed the copy, which the refusal had already put back",
    ).toEqual(shownBefore);
  });

  it("keeps a refused write a write still waiting depends on through a discard", async () => {
    harness = await hydratedHarness("queue-discard-waited", { items: held() });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "refused", body: "refused" },
    });
    const unrelated = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    if (!created.ok || !unrelated.ok) throw new Error("not queued");
    const tagged = await device.addTag(created.value.item_id ?? "", "waiting");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);
    if (!tagged.ok) return;
    // The create is refused and read back; the pass then ends at the edit,
    // before it comes to the tag that waits on the create.
    const edited = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "edited", body: "held" },
    });
    let reachable = false;
    scriptWrites(server, {
      create: [answers.validation("validation_error", "The create is invalid")],
      read: [
        (request) =>
          request.pathname === `/items/${HELD.id}`
            ? answers.updated(edited)
            : refusal(404, "item_not_found", "Item not found"),
      ],
      update: [() => (reachable ? answers.updated(edited) : answers.dropped())],
    });
    expect((await device.drain()).ok).toBe(true);
    const queue = await queueOf(device);
    const of = (id: string) => queue.find((row) => row.id === id);
    expect(of(created.value.id)?.verdict).toBe("refused");
    expect(
      of(tagged.value.id)?.verdict,
      "the tag was settled in the pass, so nothing here waits on the refused create",
    ).toBeNull();
    const kept = await device.discard(created.value.id);
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (kept.ok)
      expect(
        kept.value,
        "a discard took a refused write a write still waiting depends on, which would then wait on nothing",
      ).toBe(false);
    expect(
      (await queueOf(device)).find((row) => row.id === created.value.id),
    ).toBeDefined();
    // The witness: once the tag is refused for it, the create goes.
    reachable = true;
    expect((await device.drain()).ok).toBe(true);
    const settled = await queueOf(device);
    expect(settled.find((row) => row.id === tagged.value.id)?.verdict).toBe(
      "refused",
    );
    const discarded = await device.discard(created.value.id);
    expect(discarded.ok && discarded.value).toBe(true);
  });
});

/** The kinds a queue holds (`queue-and-verdicts/kinds-closed`). */
const WRITE_KINDS = [
  "create_item",
  "update_item",
  "delete_item",
  "restore_item",
  "transition_item",
  "create_edge",
  "update_edge",
  "delete_edge",
  "replace_tags",
  "add_tag",
  "remove_tag",
  "write_extension",
  "delete_extension",
  "upload_blob",
] as const;

describe("what a queue holds", () => {
  it("holds one kind per write, from the closed set", async () => {
    harness = await hydratedHarness("queue-kinds", { items: held() });
    const { device } = harness;
    const second = await device.create({
      type: "core.note",
      properties: { title: "other end", body: "other end" },
    });
    expect(second.ok).toBe(true);
    if (!second.ok) return;
    const other = second.value.item_id ?? "b";

    const edge = await device.createEdge({
      source: HELD.id,
      target: other,
      type: "core.references",
    });
    expect(
      edge.ok,
      `an edge could not be queued: ${JSON.stringify(edge)}`,
    ).toBe(true);
    if (!edge.ok) return;
    const edgeId = edge.value.edge_id ?? "e";

    // Every kind this build can queue, once each.
    // One at a time, and deliberately: each is its own process, and a
    // device holds the writer handle for as long as its process lives — so
    // twelve started at once would contend for it and eleven would be
    // refused as readers.
    const asked: Array<[string, () => Promise<{ ok: boolean }>]> = [
      [
        "update_item",
        () =>
          device.update(HELD.id, {
            properties: { title: "x" },
            version: HELD.version,
          }),
      ],
      [
        "update_edge",
        () =>
          device.updateEdge(edgeId, { properties: { note: "x" }, version: 0 }),
      ],
      ["add_tag", () => device.addTag(HELD.id, "alpha")],
      ["remove_tag", () => device.removeTag(HELD.id, "alpha")],
      ["replace_tags", () => device.replaceTags(HELD.id, ["gamma"])],
      [
        "write_extension",
        () => device.writeExtension(HELD.id, "app.notes", { a: 1 }),
      ],
      ["delete_extension", () => device.deleteExtension(HELD.id, "app.notes")],
      ["transition_item", () => device.transitionItem(HELD.id, "archived")],
      ["delete_item", () => device.deleteItem(HELD.id)],
      ["restore_item", () => device.restoreItem(HELD.id)],
      ["delete_edge", () => device.deleteEdge(edgeId)],
      ["upload_blob", () => device.putBlob(fileOf("note.txt", "bytes"))],
    ];
    for (const [kind, asking] of asked) {
      const outcome = await asking();
      expect(
        outcome.ok,
        `the device could not queue a ${kind}: ${JSON.stringify(outcome)}`,
      ).toBe(true);
    }

    const queue = await queueOf(device);
    const kinds = queue.map((row) => row.kind);
    for (const kind of kinds) {
      expect(
        WRITE_KINDS,
        `the queue holds a ${kind}, which is not one of the kinds the contract names: a store carrying a kind outside the set is one no drain can send`,
      ).toContain(kind);
    }
    // The other direction, and the one that matters: every kind this build
    // can queue was queued, so the set is not merely not-exceeded.
    const unreachable = WRITE_KINDS.filter((kind) => !kinds.includes(kind));
    expect(
      unreachable,
      "kinds the contract names are unreachable through this device, so the closed set is a list rather than a description of what the device does",
    ).toEqual([]);

    // One kind per item, never two. The kind is what decides the door, so a
    // item that was two kinds would be a write sent to one and read as the
    // other.
    for (const row of queue) {
      expect(
        typeof row.kind === "string" && row.kind.length > 0,
        `a queued row carries no kind at all: ${JSON.stringify(row)}`,
      ).toBe(true);
    }
    // And a purge is not among them (`device/purge-unqueued`): the binary offers no
    // command for one, so no queue can hold one.
    expect(
      WRITE_KINDS,
      "a purge is a kind the queue holds, and purging is the server's alone",
    ).not.toContain("purge_item");
  });

  it("queues an edge, a tag and an extension as writes of their own", async () => {
    harness = await hydratedHarness("queue-own-writes", { items: held() });
    const { device } = harness;

    // A create naming tags. They are not part of an item's fields, so they
    // do not ride in the create's body: each is queued on its own, waiting
    // on the create.
    const created = await device.create({
      type: "core.note",
      properties: { title: "tagged", body: "tagged" },
      tags: ["alpha", "beta"],
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const id = created.value.item_id ?? "a";

    const edge = await device.createEdge({
      source: HELD.id,
      target: id,
      type: "core.references",
    });
    expect(edge.ok).toBe(true);
    const extension = await device.writeExtension(HELD.id, "app.notes", {
      pinned: true,
    });
    expect(extension.ok).toBe(true);

    const queue = await queueOf(device);
    expect(
      queue.map((row) => row.kind),
      "the tags, the edge and the extension were not queued as writes of their own, so a verdict about the create is a verdict about all of them and a tag added elsewhere collides with a title changed here",
    ).toEqual([
      "create_item",
      "add_tag",
      "add_tag",
      "create_edge",
      "write_extension",
    ]);
    expect(
      queue.filter((row) => row.kind === "add_tag").map((row) => row.tag),
      "the queued tag writes do not say which tag each is about",
    ).toEqual(["alpha", "beta"]);
    for (const row of queue.filter((row) => row.kind === "add_tag")) {
      expect(
        row.depends_on,
        "a tag write does not wait for the create it belongs to, so it would be sent to a server with no such item",
      ).toEqual([created.value.id]);
    }

    // Nothing was dropped and nothing rode inline: the create's body carries
    // no tags, and the copy holds them.
    harness.server.copyAnswer(
      "GET",
      /^\/edges\/[^/]+$/,
      writeAnswers.edge(
        {
          id: "01a00000-0000-7000-8000-0000000000ee",
          from_id: HELD.id,
          to_id: id,
        },
        200,
      ),
    );
    scriptWrites(harness.server, {
      read: [answers.updated(wireItem({ id }), ["alpha", "beta"])],
      create: [answers.created(wireItem({ id }), ["alpha", "beta"])],
      tags: [writeAnswers.tags(["alpha", "beta"])],
      extensions: [writeAnswers.extensions({ "app.notes": { pinned: true } })],
      edges: [
        writeAnswers.edge({
          id: "01a00000-0000-7000-8000-0000000000ee",
          from_id: HELD.id,
          to_id: id,
        }),
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    const body = JSON.parse(
      harness.server.requests.find((request) => request.method === "POST")
        ?.body ?? "{}",
    ) as Record<string, unknown>;
    expect(
      "tags" in body,
      "the create carried its tags inline, so the server answers one verdict for a write and a tag, and a device cannot say which of them landed",
    ).toBe(false);

    const read = await device.get(id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect(
      read.value.tags,
      "the copy does not hold the tags the caller asked for, so a local read answers an item that never had them",
    ).toEqual(["alpha", "beta"]);
  });
});

describe("a write that is not about an item's fields", () => {
  /**
   * Every kind whose door answers with something other than an item.
   *
   * Ten of the fourteen kinds are in here. Read against the item
   * shape instead, a tag, an edge, a metadata write, an extension and a
   * delete all come back as an answer the device cannot read: the server
   * does the work, the device counts a refusal, sends it again, and kills
   * it on the fifth pass, silently, until the item goes `dead`.
   *
   * So each door is scripted with the body its own door returns. Scripting
   * them all item-shaped is a shape no server gives, and it makes every one
   * of these pass against a device that can read none of them.
   */
  it("reads the answer its own door gives, not an item's", async () => {
    harness = await hydratedHarness("queue-shapes", { items: held() });
    const { device } = harness;
    const other = await device.create({
      type: "core.note",
      properties: { title: "other end", body: "other end" },
    });
    expect(other.ok).toBe(true);
    if (!other.ok) return;
    const otherId = other.value.item_id ?? "b";
    const edge = await device.createEdge({
      source: HELD.id,
      target: otherId,
      type: "references",
    });
    expect(edge.ok).toBe(true);
    if (!edge.ok) return;
    const edgeId = edge.value.edge_id ?? "e";

    // One of each remaining kind, queued in an order that leaves the item
    // alive at the end.
    const queued: Array<[string, () => Promise<{ ok: boolean }>]> = [
      ["add_tag", () => device.addTag(HELD.id, "alpha")],
      ["remove_tag", () => device.removeTag(HELD.id, "alpha")],
      ["replace_tags", () => device.replaceTags(HELD.id, ["gamma"])],
      [
        "write_extension",
        () => device.writeExtension(HELD.id, "app.notes", { a: 1 }),
      ],
      ["delete_extension", () => device.deleteExtension(HELD.id, "app.notes")],
      [
        "update_edge",
        () =>
          device.updateEdge(edgeId, { properties: { note: "x" }, version: 0 }),
      ],
      ["delete_edge", () => device.deleteEdge(edgeId)],
      ["transition_item", () => device.transitionItem(HELD.id, "archived")],
      ["restore_item", () => device.restoreItem(HELD.id)],
      ["delete_item", () => device.deleteItem(HELD.id)],
    ];
    for (const [kind, ask] of queued) {
      const outcome = await ask();
      expect(outcome.ok, `could not queue a ${kind}`).toBe(true);
    }

    // Each door answering exactly what it answers.
    harness.server.copyAnswer(
      "GET",
      /^\/edges\/[^/]+$/,
      writeAnswers.edge(
        {
          id: edgeId,
          from_id: HELD.id,
          to_id: otherId,
        },
        200,
      ),
    );
    scriptWrites(harness.server, {
      read: [
        answers.updated(wireItem({ id: otherId })),
        answers.updated(wireItem({ id: HELD.id, version: 4 })),
      ],
      create: [answers.created(wireItem({ id: otherId }))],
      update: [answers.updated(wireItem({ id: HELD.id, version: 4 }))],
      tags: [writeAnswers.tags(["alpha"])],
      extensions: [writeAnswers.extensions({})],
      edges: [
        writeAnswers.edge({
          id: edgeId,
          from_id: HELD.id,
          to_id: otherId,
        }),
      ],
    });
    harness.server.answer("DELETE", /^\/items\/[^/]+$/, writeAnswers.ok());
    harness.server.answer("DELETE", /^\/edges\/[^/]+$/, writeAnswers.ok());
    harness.server.answer(
      "POST",
      /^\/items\/[^/]+\/restore$/,
      answers.updated(wireItem({ id: HELD.id, version: 5 })),
    );
    harness.server.answer(
      "POST",
      /^\/items\/[^/]+\/transition$/,
      answers.updated(wireItem({ id: HELD.id, version: 5, state: "archived" })),
    );

    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;

    const unanswered = drained.value.verdicts.filter(
      (verdict) => verdict.verdict === null,
    );
    expect(
      unanswered.map((verdict) => verdict.kind),
      "the device could not read the answer these doors gave, so a write the server had already taken was counted as a failure and will be killed on the fifth pass",
    ).toEqual([]);
    expect(
      drained.value.verdicts.every((verdict) => verdict.verdict === "accepted"),
      `a door the server answered plainly took a verdict other than accepted: ${JSON.stringify(drained.value.verdicts)}`,
    ).toBe(true);
    // The control: every kind actually went. Without it the absence above
    // is satisfied by a drain that sent nothing.
    expect(
      drained.value.answered,
      "the drain did not send every queued write, so the verdicts above are about a subset",
    ).toBe(queued.length + 2);
    // And none of them counted a refusal, which is what the wrong shape did.
    expect(
      drained.value.verdicts.map((verdict) => verdict.refusals),
      "a write the server answered counted a refusal against itself",
    ).toEqual(drained.value.verdicts.map(() => 0));
  });
});

describe("offline, reconnect and re-hydration", () => {
  it("queues writes while the server is unreachable", async () => {
    harness = await hydratedHarness("queue-offline", { items: held() });
    await harness.server.offline();

    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "offline", body: "offline" },
    });
    expect(
      queued.ok,
      `a device refused to queue a write while the server was unreachable, which is the one time a queue is the whole point: ${JSON.stringify(queued)}`,
    ).toBe(true);
    if (!queued.ok) return;

    const drained = await harness.device.drain();
    expect(
      drained.ok,
      `a drain against an unreachable server refused rather than leaving the queue where it was: ${JSON.stringify(drained)}`,
    ).toBe(true);
    if (!drained.ok) return;
    // An unreachable server cannot say which instance it is, so the pass
    // ends before anything is sent, and says why (`device/instance-unconfirmed` and `device/instance-unconfirmed-says`).
    expect(drained.value.answered).toBe(0);
    expect(drained.value.undelivered).toBe(1);
    expect(drained.value.unavailable).toContain("which instance");
    expect(
      drained.value.verdicts.filter((entry) => entry.verdict !== null),
      "a write the network refused was given a verdict, and a device that could not ask has not been answered",
    ).toEqual([]);

    await harness.server.online();
    const row = (await queueOf(harness.device))[0];
    expect(
      row?.verdict,
      "an outage left a verdict on a write nobody answered",
    ).toBeNull();
    expect(
      row?.refusals,
      "an unreachable server spent the ceiling, so a week offline would kill a valid write",
    ).toBe(0);
    expect(
      row?.id,
      "the write queued during the outage is gone, and the caller was told it was queued",
    ).toBe(queued.value.id);
  });

  it("drains in order on reconnect", async () => {
    harness = await hydratedHarness("queue-reconnect", { items: held() });
    const before = await harness.device.create({
      type: "core.note",
      properties: { title: "before", body: "before" },
    });
    expect(before.ok).toBe(true);
    if (!before.ok) return;
    const during = await harness.device.create({
      type: "core.note",
      properties: { title: "during", body: "during" },
    });
    expect(during.ok).toBe(true);
    if (!during.ok) return;

    // The connection dies under every create while the outage lasts, so the
    // drain that sent them is the one the reconnect follows: without it,
    // nothing was ever attempted and the order below is just the order they
    // were made. The root still answers, so the drain can confirm the
    // instance and send.
    let outage = true;
    const accepting = createDoor(harness.server);
    harness.server.answer("POST", "/items", (request) => {
      if (outage) return { kind: "drop" };
      return accepting(request);
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const attempted = creates(harness).length;
    expect(
      attempted,
      "the creates did not go out before the connection died, so nothing below is about a reconnect",
    ).toBeGreaterThan(0);
    outage = false;
    expect((await harness.device.drain()).ok).toBe(true);

    const answered = creates(harness).slice(attempted);
    expect(
      answered.filter(
        (id) => id === before.value.item_id || id === during.value.item_id,
      ),
      "the write queued first was answered after the one queued behind it, so the queue's order did not survive the reconnect",
    ).toEqual([before.value.item_id, during.value.item_id]);
  });

  it("sends nothing to another instance at the same address, keeping the queue", async () => {
    harness = await startHarness("queue-other-instance");
    const { server, device } = harness;
    const replaced = "00000000-0000-7000-8000-0000000000ff";
    let instance = SCRIPTED_INSTANCE;
    server.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance),
    );
    scriptHydration(server, {
      head: "10",
      items: held(),
      instance: () => instance,
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const queued = await device.create({
      type: "core.note",
      properties: { title: "waiting", body: "waiting" },
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    scriptWrites(server, {
      read: [answers.updated(wireItem({ id: queued.value.item_id ?? "a" }))],
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "a" }))],
    });

    instance = replaced;
    const refused = await device.drain();
    expect(
      refused.ok,
      "a drain sent the queue to another instance at the same address, onto items the copy never held",
    ).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("copy_expired");
      expect(refused.refusal.raw).toContain("instance_changed");
    }
    expect(creates(harness), "a write reached the other instance").toEqual([]);
    expect((await queueOf(device)).map((row) => row.id)).toEqual([
      queued.value.id,
    ]);
    const status = await device.status();
    expect(status.ok ? status.value.hydration : status).toBe("expired");

    // The witness: hydrated from the instance now there and released, the
    // same queue is sent to it, so the refusal above was about the instance.
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const named = await device.status();
    expect(named.ok ? named.value.instance_id : named).toBe(replaced);
    expect(await device.release({ reason: "instance_changed" })).toEqual({
      ok: true,
      value: 1,
    });
    expect((await device.drain()).ok).toBe(true);
    expect(creates(harness)).toEqual([queued.value.item_id]);
  });

  it("holds the writes queued against another instance once hydrated from the one now there, sending none until released", async () => {
    harness = await startHarness("queue-held-for-instance");
    const { server, device } = harness;
    const replaced = "00000000-0000-7000-8000-0000000000ff";
    let instance = SCRIPTED_INSTANCE;
    server.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance),
    );
    scriptHydration(server, {
      head: "10",
      items: held(),
      instance: () => instance,
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const created = await device.create({
      type: "core.note",
      properties: { title: "waiting", body: "waiting" },
    });
    const edited = await device.update(HELD.id, {
      version: HELD.version,
      properties: { title: "edited" },
    });
    expect(created.ok && edited.ok, JSON.stringify([created, edited])).toBe(
      true,
    );
    if (!created.ok || !edited.ok) return;
    const readBack = (request: { pathname: string }): Answer =>
      answers.updated(wireItem({ id: request.pathname.split("/")[2] }));
    scriptWrites(server, {
      read: [readBack],
      create: [answers.created(wireItem({ id: created.value.item_id ?? "a" }))],
      update: [answers.updated(wireItem({ id: HELD.id, version: 4 }))],
    });

    // Another instance takes the address, and the copy is built from it
    // without a drain first learning of it.
    instance = replaced;
    const rebuilt = await device.hydrate(["core.note"], "library");
    expect(rebuilt.ok, JSON.stringify(rebuilt)).toBe(true);
    const named = await device.status();
    expect(named.ok ? named.value.instance_id : named).toBe(replaced);

    const queue = await queueOf(device);
    expect(
      queue.map((row) => [row.id, row.verdict, row.reason]),
      "the writes made against the other instance were not kept, blocked for the instance change",
    ).toEqual([
      [created.value.id, "blocked", "instance_changed"],
      [edited.value.id, "blocked", "instance_changed"],
    ]);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(
      server.requests.filter(isWrite),
      "a write queued against one instance was sent to another",
    ).toEqual([]);

    // A write made against the instance now there is sent as any other.
    const fresh = await device.create({
      type: "core.note",
      properties: { title: "fresh", body: "fresh" },
    });
    expect(fresh.ok, JSON.stringify(fresh)).toBe(true);
    if (!fresh.ok) return;
    scriptWrites(server, {
      read: [readBack],
      create: [answers.created(wireItem({ id: fresh.value.item_id ?? "a" }))],
    });
    expect((await device.drain()).ok).toBe(true);
    expect(creates(harness)).toEqual([fresh.value.item_id]);

    // A held write can be withdrawn instead of sent.
    expect(await device.withdraw(edited.value.id)).toEqual({
      ok: true,
      value: [edited.value.id],
    });

    // The witness: released, the held write left is sent to the instance
    // now there, so the block was all that held it.
    expect(await device.release({ reason: "instance_changed" })).toEqual({
      ok: true,
      value: 1,
    });
    scriptWrites(server, {
      read: [readBack],
      create: [answers.created(wireItem({ id: created.value.item_id ?? "a" }))],
      update: [answers.updated(wireItem({ id: HELD.id, version: 4 }))],
    });
    expect((await device.drain()).ok).toBe(true);
    expect(creates(harness)).toEqual([
      fresh.value.item_id,
      created.value.item_id,
    ]);
    expect(
      server.requests.filter(
        (request) => request.method === "PATCH" && isWrite(request),
      ),
      "the withdrawn edit was sent",
    ).toEqual([]);
  });

  it("names the copy's instance on each write a drain sends, an upload among them", async () => {
    harness = await hydratedHarness("queue-names-instance", { items: held() });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "named", body: "named" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const upload = await device.putBlob(fileOf("named.txt", "named bytes\n"));
    expect(upload.ok, JSON.stringify(upload)).toBe(true);
    scriptWrites(server, {
      read: [answers.updated(wireItem({ id: created.value.item_id ?? "a" }))],
      create: [answers.created(wireItem({ id: created.value.item_id ?? "a" }))],
    });
    acceptUploads(server);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);

    const sent = server.requests.filter(isWrite);
    expect(
      sent.map((request) => `${request.method} ${request.pathname}`).sort(),
    ).toEqual(["POST /blobs", "POST /items"]);
    for (const request of sent) {
      expect(
        request.headers["x-marfa-instance-id"],
        `${request.method} ${request.pathname} did not name the copy's instance`,
      ).toBe(SCRIPTED_INSTANCE);
    }
  });

  it("ends the drain copy_expired where another instance refuses a write, sending nothing more and keeping the queue", async () => {
    harness = await hydratedHarness("queue-instance-changed", {
      items: held(),
    });
    const { device, server } = harness;
    const first = await device.create({
      type: "core.note",
      properties: { title: "first", body: "first" },
    });
    const second = await device.create({
      type: "core.note",
      properties: { title: "second", body: "second" },
    });
    expect(first.ok && second.ok, JSON.stringify([first, second])).toBe(true);
    if (!first.ok || !second.ok) return;
    const before = await queueOf(device);
    // Another instance took the address after the drain confirmed this one,
    // so the root still names it and the write is what meets the other.
    let elsewhere = true;
    let made = 0;
    scriptWrites(server, {
      create: [
        (request) => {
          if (elsewhere)
            return refusal(
              409,
              "instance_changed",
              "another instance at this address",
            );
          made += 1;
          return answers.created(
            wireItem({ id: (JSON.parse(request.body) as { id: string }).id }),
          );
        },
      ],
      read: [
        (request) =>
          answers.updated(wireItem({ id: request.pathname.split("/")[2] })),
      ],
    });

    const refused = await device.drain();
    expect(
      refused.ok,
      "a drain went on past a write another instance refused",
    ).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("copy_expired");
      expect(refused.refusal.raw).toContain("instance_changed");
    }
    expect(
      creates(harness),
      "a write was sent after another instance refused one",
    ).toEqual([first.value.item_id]);
    const after = await queueOf(device);
    expect(
      after.map((row) => [
        row.id,
        row.idempotency_key,
        row.verdict,
        row.refusals,
      ]),
      "the refusal was taken as the write's own, or the queue was not kept",
    ).toEqual(before.map((row) => [row.id, row.idempotency_key, null, 0]));
    const status = await device.status();
    expect(status.ok ? status.value.hydration : status).toBe("expired");

    // The witness: hydrated again, the same writes go out under their keys.
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    elsewhere = false;
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(made).toBe(2);
    const keys = server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      )
      .map((request) => request.headers["idempotency-key"]);
    expect(keys).toEqual([
      before[0]?.idempotency_key,
      before[0]?.idempotency_key,
      before[1]?.idempotency_key,
    ]);
  });

  it("expires the copy where another instance refuses the lookup a keyed create asks, sending the create nowhere", async () => {
    harness = await hydratedHarness("queue-lookup-instance-changed", {
      items: held(),
    });
    const { device, server } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "keyed", body: "keyed" },
      source: SERVED_SOURCE,
      sourceId: "keyed-1",
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    scriptWrites(server, {
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "a" }))],
      lookup: [
        refusal(409, "instance_changed", "another instance at this address"),
      ],
    });

    const refused = await device.drain();
    expect(refused.ok).toBe(false);
    if (!refused.ok) {
      expect(refused.refusal.code).toBe("copy_expired");
      expect(refused.refusal.raw).toContain("instance_changed");
    }
    const lookups = server.requests.filter(
      (request) => request.pathname === "/items/lookup",
    );
    // The witness: the lookup was asked, naming the copy's instance.
    expect(
      lookups.map((request) => request.headers["x-marfa-instance-id"]),
    ).toEqual([SCRIPTED_INSTANCE]);
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ),
      "the create was sent",
    ).toEqual([]);
    expect(
      (await queueOf(device)).map((row) => [row.id, row.verdict, row.refusals]),
    ).toEqual([[queued.value.id, null, 0]]);
    const status = await device.status();
    expect(
      status.ok ? status.value.hydration : status,
      "the drain told of another instance and left the copy current",
    ).toBe("expired");
  });

  it("judges afresh a keyed create another instance refused, though an earlier attempt went unanswered", async () => {
    harness = await hydratedHarness("queue-instance-changed-afresh", {
      items: held(),
    });
    const { device, server } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "keyed", body: "keyed" },
      source: SERVED_SOURCE,
      sourceId: "keyed-afresh",
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    const holder = "01a00000-0000-7000-8000-0000000000fe";
    let phase: "unanswered" | "elsewhere" | "here" = "unanswered";
    scriptWrites(server, {
      create: [
        (request) =>
          phase === "unanswered"
            ? refusal(503, "unavailable", "the server is busy")
            : phase === "elsewhere"
              ? refusal(
                  409,
                  "instance_changed",
                  "another instance at this address",
                )
              : answers.created(
                  wireItem({
                    id:
                      (JSON.parse(request.body) as { id?: string }).id ??
                      holder,
                  }),
                ),
      ],
      // No item holds the key where the copy was hydrated; one does on the
      // instance that is there now.
      lookup: [
        (_request) =>
          phase !== "here"
            ? answers.lookup([])
            : answers.lookup([
                wireItem({
                  id: holder,
                  source: SERVED_SOURCE,
                  source_id: "keyed-afresh",
                }),
              ]),
      ],
      read: [
        (request) =>
          answers.updated(wireItem({ id: request.pathname.split("/")[2] })),
      ],
    });
    // Sent to the instance the copy came from, which could not say what it
    // did with it.
    await device.drain();
    phase = "elsewhere";
    const refused = await device.drain();
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.raw).toContain("instance_changed");

    phase = "here";
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await device.drain();
    const sent = server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      )
      .map((request) => JSON.parse(request.body) as { tier?: string });
    expect(sent).toHaveLength(3);
    // The witness: the attempts before carried the tier their lookup chose.
    expect(sent.slice(0, 2).map((body) => body.tier)).toEqual([
      "library",
      "library",
    ]);
    expect(
      sent[2]?.tier,
      "the body another instance refused was sent unchanged, not judged on the instance now there",
    ).toBeUndefined();
  });

  it("sends nothing while the server cannot say which instance it is", async () => {
    harness = await startHarness("queue-instance-unknown");
    const { server, device } = harness;
    let restarting = false;
    server.copyAnswer("GET", "/", () =>
      restarting
        ? refusal(503, "unavailable", "restarting")
        : answers.root(Number(BUILT_FOR)),
    );
    scriptHydration(server, { head: "10", items: held() });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const queued = await device.create({
      type: "core.note",
      properties: { title: "waiting", body: "waiting" },
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    scriptWrites(server, {
      read: [answers.updated(wireItem({ id: queued.value.item_id ?? "a" }))],
      create: [answers.created(wireItem({ id: queued.value.item_id ?? "a" }))],
    });

    // A restart is when another instance appears at the address, so a root
    // that cannot answer is no confirmation.
    restarting = true;
    const waited = await device.drain();
    expect(waited.ok, JSON.stringify(waited)).toBe(true);
    if (waited.ok) {
      expect(waited.value.answered).toBe(0);
      expect(waited.value.undelivered).toBe(1);
      expect(waited.value.unavailable).toContain("which instance");
    }
    expect(
      creates(harness),
      "a write was sent to a server whose instance the drain could not confirm",
    ).toEqual([]);
    const after = await queueOf(device);
    expect(
      after.map((row) => [row.id, row.verdict, row.refusals]),
      "the write was answered or counted against while nothing was sent",
    ).toEqual([[queued.value.id, null, 0]]);

    // The witness: once the root answers, the same drain sends it.
    restarting = false;
    expect((await device.drain()).ok).toBe(true);
    expect(creates(harness)).toEqual([queued.value.item_id]);
  });

  it("keeps the queue through a re-hydration", async () => {
    harness = await hydratedHarness("queue-rehydrate", { items: held() });
    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "survives", body: "survives" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;

    // A re-hydration clears the working copy: items, edges, tags and the
    // search index all go. The queue is not part of the copy and must not.
    const again = await harness.device.hydrate(["core.note"], "library");
    expect(
      again.ok,
      `the re-hydration this case turns on did not happen: ${JSON.stringify(again)}`,
    ).toBe(true);

    const after = await queueOf(harness.device);
    expect(
      after.map((row) => row.id),
      "a re-hydration cleared the queue, so writes a caller was told were queued went with the copy and nothing reports them",
    ).toEqual([queued.value.id]);
    expect(
      after[0]?.idempotency_key,
      "the queue survived the re-hydration with a different key, so a write already answered would be written a second time",
    ).toBe(queued.value.idempotency_key);
  });

  it("shows an unanswered local write to a local read", async () => {
    harness = await hydratedHarness("queue-local-read", { items: held() });
    // The title and the body carry different words on purpose: the index
    // holds both, so a search for a word the body still says would find the
    // item whether or not the title was reindexed.
    const queued = await harness.device.create({
      type: "core.note",
      properties: { title: "unanswered", body: "a body that does not change" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const id = queued.value.item_id ?? "a";

    const read = await harness.device.get(id);
    expect(
      read.ok,
      `an item the device had just written was not readable locally, so a caller told the write was queued cannot see what they wrote: ${JSON.stringify(read)}`,
    ).toBe(true);
    if (!read.ok) return;
    expect(read.value.properties.title).toBe("unanswered");

    // Findable, not merely readable by an id the caller happens to hold. A
    // item that can only be reached by its id is an item a person cannot find,
    // and the id is the one thing they did not choose.
    const found = await harness.device.search("unanswered");
    expect(
      found.ok,
      `a local search refused while a write was outstanding: ${JSON.stringify(found)}`,
    ).toBe(true);
    if (!found.ok) return;
    expect(
      found.value.map((hit) => hit.item.id),
      "an item the device wrote and nobody has answered is not in the local index, so a person searching for what they just wrote is told it is not there",
    ).toEqual([id]);

    // And an edit nobody has answered is findable by what it changed, not
    // only by what the item said before.
    const edited = await harness.device.update(id, {
      properties: { title: "reworded" },
      version: 0,
    });
    expect(edited.ok).toBe(true);
    const afterEdit = await harness.device.search("reworded");
    expect(afterEdit.ok).toBe(true);
    if (!afterEdit.ok) return;
    expect(
      afterEdit.value.map((hit) => hit.item.id),
      "an edit nobody has answered is not in the local index, so the index answers what the item used to say",
    ).toEqual([id]);
    // The control: the words it no longer carries no longer find it, so the
    // index was rewritten rather than merely added to.
    const stale = await harness.device.search("unanswered");
    expect(stale.ok).toBe(true);
    if (!stale.ok) return;
    expect(
      stale.value,
      "the index still answers the title the edit replaced, so it grows a copy per edit and a search answers items that no longer say what it matched",
    ).toEqual([]);
    expect(
      read.value.version,
      "the local item carries a version the server mints, so nothing can tell it from an item the server has answered for",
    ).toBe(0);

    // And it is reconciled to the server's item when the verdict arrives,
    // which is the other half of the statement.
    // Both doors: the edit above is queued too, so a drain sends a create
    // and then the update that depends on it.
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id,
            version: 1,
            properties: {
              title: "reworded",
              body: "a body that does not change",
            },
          }),
        ),
        answers.updated(
          wireItem({
            id,
            version: 2,
            properties: {
              title: "as the server took it",
              body: "a body that does not change",
            },
          }),
        ),
      ],
      create: [
        answers.created(
          wireItem({
            id,
            version: 1,
            properties: {
              title: "reworded",
              body: "a body that does not change",
            },
          }),
        ),
      ],
      update: [
        answers.updated(
          wireItem({
            id,
            version: 2,
            properties: {
              title: "as the server took it",
              body: "a body that does not change",
            },
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    const settled = await harness.device.get(id);
    expect(settled.ok).toBe(true);
    if (!settled.ok) return;
    expect(
      settled.value.version,
      "the working copy kept its own version after the server answered, so the item it holds is one the server never wrote",
    ).toBe(2);
    expect(settled.value.properties.title).toBe("as the server took it");
  });
});

describe("an answer the device applies keeps what it has not had answered", () => {
  /** A create door that takes whatever it is sent, at version 1. */
  function acceptCreates(harnessUnderTest: Harness): void {
    scriptWrites(harnessUnderTest.server, {
      create: [createDoor(harnessUnderTest.server)],
    });
  }

  it("keeps the writes it has not had answered through the answer to an earlier one", async () => {
    harness = await hydratedHarness("queue-overlay-answer", { items: held() });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "as created", body: "the body" },
    });
    const binned = await device.create({
      type: "core.note",
      properties: { title: "to be binned", body: "going" },
    });
    expect(note.ok && binned.ok).toBe(true);
    if (!note.ok || !binned.ok) return;
    const id = note.value.item_id ?? "a";
    const binnedId = binned.value.item_id ?? "b";
    expect(
      (
        await device.update(id, {
          properties: { title: "edited before any answer" },
          version: 0,
        })
      ).ok,
    ).toBe(true);
    expect((await device.addTag(id, "favorite")).ok).toBe(true);
    expect((await device.deleteItem(binnedId)).ok).toBe(true);

    // The creates are answered and nothing after them is: every later door
    // fails the way an environment fails, so those writes are still
    // unanswered when the drain returns.
    acceptCreates(harness);
    scriptWrites(server, {
      update: [answers.serverFault()],
      tags: [answers.serverFault()],
    });
    server.answer("DELETE", /^\/items\/[^/]+$/, answers.serverFault());
    expect((await device.drain()).ok).toBe(true);

    const read = await device.get(id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    // The witness: the create's answer was adopted, so what follows is about
    // an item that took the server's fields and not one nothing touched.
    expect(
      read.value.version,
      "the create's answer was not adopted, so nothing here is about an answer laid over waiting writes",
    ).toBe(1);
    expect(
      read.value.properties.title,
      "the answer to the create erased the edit queued after it, so the copy shows the write as undone while the queue still sends it",
    ).toBe("edited before any answer");
    expect(
      read.value.tags,
      "the answer to the create erased the tag queued after it, and a tag's own answer carries no item to put it back",
    ).toEqual(["favorite"]);

    const listed = await device.list();
    expect(listed.ok).toBe(true);
    expect(
      listed.ok ? listed.value.map((item) => item.id) : [],
      "the answer to a create brought back an item the device had already put in the bin, and a delete's own answer carries no item to take it away again",
    ).not.toContain(binnedId);
    // The witness: the item is held, in the bin, so the absence above is the
    // waiting delete laid over it and not an item that went missing.
    const everything = await device.list({ allStates: true });
    expect(
      everything.ok
        ? everything.value.find((item) => item.id === binnedId)?.state
        : undefined,
    ).toBe("trashed");

    // Waiting as `queue-and-verdicts/waiting-over-answer` means it:
    // unanswered, or held behind a write ahead of it that is.
    const waiting = (await queueOf(device)).filter(
      (row) => row.verdict === null || row.verdict === "blocked",
    );
    expect(
      waiting.map((row) => row.kind).sort(),
      "the writes after the creates were not left waiting, so the absences above are not about unanswered writes",
    ).toEqual(["add_tag", "delete_item", "update_item"]);
  });

  it("moves the copy onto the item a create lands on, with every write waiting on it", async () => {
    const OTHER = { id: "01a00000-0000-7000-8000-00000000000b", version: 1 };
    harness = await hydratedHarness("queue-create-lands-on-held", {
      items: {
        "core.note": [
          ...held()["core.note"],
          { item: { id: OTHER.id, version: OTHER.version } },
        ],
      },
    });
    const { device, server } = harness;
    // A create carrying the natural key of an item the server holds, and the
    // writes queued on the item it made here before it was answered.
    const created = await device.create({
      type: "core.note",
      properties: { title: "the same note", body: "b" },
      source: "notes",
      sourceId: "shared.md",
      version: HELD.version,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    for (const queued of [
      await device.update(local, {
        properties: { title: "edited here" },
        version: 0,
      }),
      await device.addTag(local, "kept"),
      await device.createEdge({
        source: local,
        target: OTHER.id,
        type: "references",
      }),
    ]) {
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }
    // The witness: every write was queued against the id minted here, so its
    // absence from the wire below is the move and not a write never queued.
    expect(
      (await queueOf(device)).filter((row) => row.item_id === local),
    ).toHaveLength(4);

    const currentRows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      read: [
        (request) => {
          const row = currentRows.get(request.pathname.split("/").at(-1) ?? "");
          return row === undefined
            ? refusal(404, "item_not_found", "No such item")
            : answers.updated(row);
        },
      ],
      // The server resolves the pair onto the item it holds.
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            properties: Record<string, unknown>;
          };
          const currentRow = wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: sent.properties,
            source: "notes",
            source_id: "shared.md",
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.created(currentRow);
        },
      ],
      update: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            version: number;
            properties: Record<string, unknown>;
          };
          const currentRow = wireItem({
            id: request.pathname.split("/").at(-1) ?? "",
            version: sent.version + 1,
            properties: sent.properties,
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.updated(currentRow);
        },
      ],
      tags: [{ kind: "json", status: 200, body: {} }],
      edges: [{ kind: "json", status: 201, body: {} }],
    });
    expect((await device.drain()).ok).toBe(true);

    const sent = server.requests.filter((request) => request.method !== "GET");
    expect(
      sent
        .filter(
          (request) =>
            request.pathname.includes(local) || request.body.includes(local),
        )
        .map((request) => `${request.method} ${request.pathname}`),
      "a write waiting on the create went to the id minted here, which the server never held",
    ).toEqual([]);
    const update = sent.find(
      (request) =>
        request.method === "PATCH" && request.pathname === `/items/${HELD.id}`,
    );
    expect(
      (JSON.parse(update?.body ?? "{}") as { version?: number }).version,
      "the edit was not sent on the version the create was answered with",
    ).toBe(HELD.version + 1);
    expect(
      sent.some(
        (request) =>
          request.method === "POST" &&
          request.pathname === `/items/${HELD.id}/tags`,
      ),
    ).toBe(true);
    expect(
      sent
        .filter((request) => request.pathname === "/edges")
        .map(
          (request) =>
            (JSON.parse(request.body) as { from_id?: string }).from_id,
        ),
    ).toEqual([HELD.id]);
    expect(
      (await device.get(local)).ok,
      "the item minted here is still held beside the one the server answered with, so the copy holds one note twice",
    ).toBe(false);
    expect((await device.get(HELD.id)).ok).toBe(true);
  });

  it("refuses a create whose natural key names an item, and moves the copy onto that item", async () => {
    // Another device's create landed under the same natural key after this
    // copy last read, so the create here, conditional on nothing being there,
    // is refused, and the envelope names the item that is (`versions/create-names-item`).
    const OTHER = { id: "01a00000-0000-7000-8000-00000000000b", version: 1 };
    const THEIRS = { id: "01a00000-0000-7000-8000-0000000000c1", version: 2 };
    harness = await hydratedHarness("queue-create-refused-onto-held", {
      items: { "core.note": [{ item: { id: OTHER.id, version: 1 } }] },
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "raced.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const edit = await device.update(local, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    const tagged = await device.addTag(local, "kept");
    const linked = await device.createEdge({
      source: local,
      target: OTHER.id,
      type: "references",
    });
    for (const queued of [edit, tagged, linked]) {
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }
    // The witness: the edit waits on the create, so its absence from the
    // wire below is the refusal and not a write that was never queued.
    expect(edit.ok && edit.value.depends_on).toEqual([created.value.id]);

    const theirs = {
      id: THEIRS.id,
      version: THEIRS.version,
      properties: { title: "theirs", body: "theirs" },
      source: "notes",
      source_id: "raced.md",
    };
    scriptWrites(server, {
      create: [
        answers.ancestorUnavailable(
          {
            id: THEIRS.id,
            version: THEIRS.version,
            properties: theirs.properties,
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: "raced.md",
            type: "core.note",
          },
          0,
        ),
      ],
      // The item read by the id the envelope named, to hold it.
      read: [answers.updated(wireItem(theirs))],
      update: [
        (request) =>
          answers.updated(
            wireItem({
              ...theirs,
              version:
                (JSON.parse(request.body) as { version: number }).version + 1,
              properties: { title: "edited after", body: "theirs" },
            }),
          ),
      ],
      tags: [{ kind: "json", status: 200, body: {} }],
      edges: [edgeCreateDoor(server)],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;

    const verdictOf = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id);
    expect(
      [
        verdictOf(created.value.id)?.verdict,
        verdictOf(created.value.id)?.reason,
      ],
      "a create the server refused because the item it would make is there was held for a release that can only meet the same refusal",
    ).toEqual(["refused", "ancestor_unavailable"]);
    expect(
      verdictOf(created.value.id)?.item_id,
      "the drain reported the create against the id minted here, which names nothing",
    ).toBe(THEIRS.id);
    expect(
      verdictOf(edit.ok ? edit.value.id : "")?.verdict,
      "an edit based on the refused create was sent, over an item this device never read",
    ).toBe("refused");
    expect(
      verdictOf(tagged.ok ? tagged.value.id : "")?.verdict,
      "the tag waited on a create that will never land, although the item it names exists",
    ).toBe("accepted");
    expect(verdictOf(linked.ok ? linked.value.id : "")?.verdict).toBe(
      "accepted",
    );

    const sent = server.requests.filter(isWrite);
    expect(
      sent
        .filter(
          (request) =>
            request.pathname.includes(local) || request.body.includes(local),
        )
        .map((request) => `${request.method} ${request.pathname}`),
      "a write went to the id minted here, which the server never held",
    ).toEqual([]);
    expect(
      sent.filter((request) => request.method === "PATCH"),
      "the edit based on the refused create went out",
    ).toEqual([]);
    expect(
      sent.map((request) => `${request.method} ${request.pathname}`),
    ).toEqual(["POST /items", `POST /items/${THEIRS.id}/tags`, "POST /edges"]);

    // One item, the server's, as the server holds it.
    expect(
      (await device.get(local)).ok,
      "the item minted here is still held beside the one the server named, so the copy holds one note twice",
    ).toBe(false);
    const holding = await device.get(THEIRS.id);
    expect(holding.ok, JSON.stringify(holding)).toBe(true);
    if (!holding.ok) return;
    expect(holding.value.version).toBe(THEIRS.version);
    expect(holding.value.properties.title).toBe("theirs");
    // The queue keeps the reason the drain reported (`queue-and-verdicts/refused-contract`), which is what a caller reads after the pass.
    const kept = (await queueOf(device)).find(
      (row) => row.id === created.value.id,
    );
    expect([kept?.verdict, kept?.reason]).toEqual([
      "refused",
      "ancestor_unavailable",
    ]);

    // And a write after it does not wait on the refused create: it is sent,
    // on the version the copy holds.
    const later = await device.update(THEIRS.id, {
      properties: { title: "edited after" },
      version: THEIRS.version,
    });
    expect(later.ok, JSON.stringify(later)).toBe(true);
    if (!later.ok) return;
    expect(later.value.depends_on).toEqual([]);
    expect((await device.drain()).ok).toBe(true);
    const patch = server.requests.find(
      (request) =>
        request.method === "PATCH" &&
        request.pathname === `/items/${THEIRS.id}`,
    );
    expect(
      (JSON.parse(patch?.body ?? "{}") as { version?: number }).version,
    ).toBe(THEIRS.version);
  });

  it("preserves a refused create while its natural-key target cannot be read", async () => {
    // The original receipt settles while identity adoption awaits a current readable target.
    const GONE = "01a00000-0000-7000-8000-0000000000c9";
    const current = {
      id: GONE,
      version: 2,
      properties: { title: "gone" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "gone.md",
      type: "core.note",
    };
    for (const [label, refused, reason, read] of [
      [
        "unread",
        answers.ancestorUnavailable(current, 0),
        "ancestor_unavailable",
        refusal(404, "item_not_found", "Item not found"),
      ],
      [
        "stale",
        answers.versionConflict(
          current,
          { ...current, version: 1 },
          ["title"],
          { fields: {}, default: "last_writer_wins" },
        ),
        "version_conflict",
        refusal(404, "item_not_found", "Item not found"),
      ],
    ] as const) {
      const own = await hydratedHarness(
        `queue-create-refused-onto-gone-${label}`,
        {
          items: held(),
        },
      );
      try {
        const created = await own.device.create({
          type: "core.note",
          properties: { title: "mine", body: "mine" },
          source: "notes",
          sourceId: "gone.md",
          version: 0,
        });
        expect(created.ok).toBe(true);
        if (!created.ok) return;
        const local = created.value.item_id ?? "";
        scriptWrites(own.server, {
          create: [refused],
          read: [read],
        });
        const drained = await own.device.drain();
        expect(drained.ok, JSON.stringify(drained)).toBe(true);
        if (!drained.ok) return;
        // The witness: the device did go to read the item it would have
        // moved onto.
        expect(
          own.server.requests.some(
            (request) =>
              request.method === "GET" && request.pathname === `/items/${GONE}`,
          ),
        ).toBe(true);
        const [verdict] = drained.value.verdicts;
        expect(
          [verdict?.verdict, verdict?.reason],
          "a create was refused onto an item the device could not hold, leaving its copy holding nothing under the key",
        ).toEqual(["refused", reason]);
        expect((await own.device.get(local)).ok).toBe(true);
      } finally {
        await own.stop();
      }
    }
  });

  it("goes on with the queue while a refused create's natural-key target cannot be read", async () => {
    const GONE = "01a00000-0000-7000-8000-0000000000ca";
    harness = await hydratedHarness("queue-landed-absent-goes-on", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "gone.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const tagged = await device.addTag(local, "kept");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);
    if (!tagged.ok) return;
    const unrelated = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(unrelated.ok, JSON.stringify(unrelated)).toBe(true);
    if (!unrelated.ok) return;
    scriptWrites(server, {
      create: [
        answers.ancestorUnavailable(
          {
            id: GONE,
            version: 2,
            properties: { title: "gone" },
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: "gone.md",
            type: "core.note",
          },
          0,
        ),
      ],
      // The item the key named has gone from the server since, into the bin
      // or past what the key reads.
      read: [
        (request) =>
          request.pathname === `/items/${HELD.id}`
            ? answers.updated(
                wireItem({
                  id: HELD.id,
                  version: HELD.version + 1,
                  properties: { title: "edited", body: "held" },
                }),
              )
            : refusal(404, "item_not_found", "Item not found"),
      ],
      update: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "edited", body: "held" },
          }),
        ),
      ],
    });
    const patches = () =>
      server.requests.filter((request) => request.method === "PATCH").length;
    for (let pass = 0; pass < 2; pass += 1) {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
    }
    expect(
      patches(),
      "a write that waits for nothing never went, because the read of an item the server no longer holds ended every drain",
    ).toBe(1);
    const queue = await queueOf(device);
    const of = (id: string) => queue.find((row) => row.id === id);
    expect(of(unrelated.value.id)?.verdict).toBe("accepted");
    // The refused create keeps what it carried, and the tag waiting on it
    // waits still, rather than going to an item nobody can read.
    expect([
      of(created.value.id)?.verdict,
      of(created.value.id)?.reason,
    ]).toEqual(["refused", "ancestor_unavailable"]);
    expect([of(tagged.value.id)?.verdict, of(tagged.value.id)?.reason]).toEqual(
      ["blocked", "awaiting_dependency"],
    );
    expect((await device.get(local)).ok).toBe(true);
    expect(
      server.requests.filter((request) => request.pathname.endsWith("/tags")),
    ).toEqual([]);
    // And in a later drain, still unable to read that item, a write queued
    // since goes too.
    const later = await device.update(HELD.id, {
      properties: { title: "again" },
      version: HELD.version + 1,
    });
    expect(later.ok, JSON.stringify(later)).toBe(true);
    expect((await device.drain()).ok).toBe(true);
    expect(
      patches(),
      "a write queued after the first drain did not go in a later one",
    ).toBe(2);
  });

  it("holds the item a read returns after a create refused ancestor_unavailable, not the item the envelope named", async () => {
    const THEIRS = "01a00000-0000-7000-8000-0000000000cc";
    harness = await hydratedHarness("queue-landed-ancestor-read", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "read-again.md",
      version: 0,
    });
    if (!created.ok) throw new Error(JSON.stringify(created));
    scriptWrites(server, {
      create: [
        answers.ancestorUnavailable(
          {
            id: THEIRS,
            version: 2,
            properties: { title: "the envelope's", body: "theirs" },
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: "read-again.md",
            type: "core.note",
          },
          0,
        ),
      ],
      // Another write landed between the refusal and the read.
      read: [
        answers.updated(
          wireItem({
            id: THEIRS,
            version: 3,
            properties: { title: "the read's", body: "theirs" },
            source: "notes",
            source_id: "read-again.md",
          }),
        ),
      ],
    });
    const drained = await device.drain();
    expect(drained.ok && drained.value.verdicts[0]?.verdict).toBe("refused");
    const landed = await device.get(THEIRS);
    expect(
      landed.ok ? [landed.value.version, landed.value.properties.title] : [],
      "the copy took the item the refusal named rather than the item a read of it returned",
    ).toEqual([3, "the read's"]);
  });

  it("holds a write made to a refused create's item until a read finds the item its natural key names", async () => {
    const {
      device,
      server,
      created,
      tagged,
      edited,
      linked,
      theirs,
      readable,
    } = await heldBehindUnfoundLanding("queue-landed-absent-later-write");
    let queue = await queueOf(device);
    const of = (id: string) => queue.find((row) => row.id === id);
    for (const write of [tagged.id, edited.id, linked.id]) {
      expect([
        of(write)?.verdict,
        of(write)?.reason,
        of(write)?.depends_on,
      ]).toEqual(["blocked", "awaiting_dependency", [created.id]]);
    }
    const listed = await device.text(["queue"]);
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    const heldLine = listed.value
      .split("\n")
      .find((text) => text.startsWith("update_item"));
    expect(heldLine, listed.value).toContain(`waiting on ${created.id}`);
    readable();
    const third = await device.drain();
    expect(third.ok, JSON.stringify(third)).toBe(true);
    queue = await queueOf(device);
    expect(
      [of(tagged.id)?.verdict, of(edited.id)?.verdict, of(linked.id)?.verdict],
      "once the item was found, the tag or the edge did not go to it, or the edit made against the item this device created did",
    ).toEqual(["accepted", "refused", "accepted"]);
    expect(
      server.requests
        .filter(isWrite)
        .map((request) => `${request.method} ${request.pathname}`),
    ).toEqual(["POST /items", `POST /items/${theirs}/tags`, "POST /edges"]);
    const edge = server.requests.find(
      (request) => request.method === "POST" && request.pathname === "/edges",
    );
    expect(JSON.parse(edge?.body ?? "{}").to_id).toBe(theirs);
  });

  it("discards a refused create no read can land, refusing unsent the writes waiting on it", async () => {
    const { device, server, created, local, tagged, edited, linked, theirs } =
      await heldBehindUnfoundLanding("queue-landed-absent-discard", true);
    // Waits on the edge's create, not on the create discarded, so it is
    // refused in turn.
    const annotated = await device.updateEdge(linked.edge_id ?? "", {
      properties: { note: "waits on the edge" },
      version: 0,
    });
    if (!annotated.ok || annotated.value === null)
      throw new Error(JSON.stringify(annotated));
    const annotation = annotated.value;
    expect(annotation.depends_on).toEqual([linked.id]);
    const pins = async () => {
      const status = await device.status();
      if (!status.ok) throw new Error(JSON.stringify(status));
      return status.value.pinned;
    };
    const writesSent = () =>
      server.requests
        .filter(isWrite)
        .map((request) => `${request.method} ${request.pathname}`);
    const readsOfTheirs = () =>
      server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${theirs}`,
      ).length;
    const lineOf = (text: string, kind: string) =>
      text.split("\n").find((line) => line.startsWith(kind));

    const before = await device.text(["queue"]);
    expect(before.ok, JSON.stringify(before)).toBe(true);
    if (!before.ok) return;
    expect(
      lineOf(before.value, "create_item"),
      "the queue did not say what a person can do about a create no read can land",
    ).toContain(
      `its natural key names ${theirs}, which no read has found; discard it to refuse the writes waiting on it`,
    );
    // The witnesses: the minted item and the edge made to it are in the copy,
    // the edit's line says what it waits on, and every drain so far read the
    // item the create's natural key names.
    expect(lineOf(before.value, "update_item")).toContain(
      `waiting on ${created.id}`,
    );
    expect((await device.get(local)).ok).toBe(true);
    const listedBefore = await device.list();
    expect(
      listedBefore.ok && listedBefore.value.map((item) => item.id),
    ).toContain(local);
    const edgesBefore = await device.edgesTo(local);
    expect(edgesBefore.ok && edgesBefore.value.map((edge) => edge.id)).toEqual([
      linked.edge_id,
    ]);
    const readsBefore = readsOfTheirs();
    expect(readsBefore).toBeGreaterThan(0);

    const discarded = await device.discard(created.id);
    expect(discarded.ok && discarded.value, JSON.stringify(discarded)).toBe(
      true,
    );
    let queue = await queueOf(device);
    expect(
      queue.find((row) => row.id === created.id),
      "the discarded create stayed in the queue",
    ).toBeUndefined();
    for (const write of [tagged, edited, linked, annotation]) {
      const row = queue.find((each) => each.id === write.id);
      expect(
        [row?.verdict, row?.reason, row?.body],
        "a write waiting on the discarded create was not refused unsent with what it carried",
      ).toEqual([
        "refused",
        "the create_item it waits for was discarded",
        write.body,
      ]);
    }
    expect(
      (await device.get(local)).ok,
      "the copy kept the item the discarded create minted, which the server never held",
    ).toBe(false);
    const listedAfter = await device.list();
    expect(listedAfter.ok, JSON.stringify(listedAfter)).toBe(true);
    expect(
      listedAfter.ok && listedAfter.value.map((item) => item.id),
    ).not.toContain(local);
    expect(
      listedAfter.ok && listedAfter.value.map((item) => item.id),
    ).toContain(HELD.id);
    expect(
      await pins(),
      "the pin of the discarded create's item went before a read said the server holds no such item",
    ).toContain(local);
    const edgesAfter = await device.edgesFrom(HELD.id);
    expect(
      edgesAfter.ok && edgesAfter.value.map((edge) => edge.id),
      "the copy kept the edge made to the discarded create's item",
    ).not.toContain(linked.edge_id);
    const after = await device.text(["queue"]);
    expect(after.ok, JSON.stringify(after)).toBe(true);
    if (!after.ok) return;
    expect(
      lineOf(after.value, "update_item"),
      "a refused write said it waits on a create the queue no longer holds",
    ).not.toContain("waiting on");

    const released = await device.release({ id: edited.id });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    expect(
      released.ok && released.value,
      "a write refused for a discarded create was released, and it then waits for a write the queue no longer holds",
    ).toBe(0);
    expect((await device.drain()).ok).toBe(true);
    expect(
      writesSent(),
      "a write refused for a discarded create was sent",
    ).toEqual(["POST /items"]);
    expect(
      readsOfTheirs(),
      "a drain after the discard read the item the discarded create's natural key names",
    ).toBe(readsBefore);
    expect(
      await pins(),
      "the pin of the discarded create's item stayed after a read found no such item",
    ).not.toContain(local);

    for (const write of [tagged, edited, linked, annotation]) {
      const taken = await device.discard(write.id);
      expect(taken.ok && taken.value, JSON.stringify(taken)).toBe(true);
    }
    queue = await queueOf(device);
    expect(queue, "the queue did not empty").toEqual([]);
    expect((await device.drain()).ok).toBe(true);
    expect(writesSent()).toEqual(["POST /items"]);
  });

  it("reads the item a create landed on again after a failure that clears on its own", async () => {
    // Failed reads retry without resending or changing the settled refusal.
    const THEIRS = "01a00000-0000-7000-8000-0000000000c8";
    const current = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "raced.md",
      type: "core.note",
    };
    const theirs = answers.updated(
      wireItem({
        id: THEIRS,
        version: 1,
        properties: current.properties,
        source: "notes",
        source_id: "raced.md",
      }),
    );
    harness = await hydratedHarness("queue-landed-read-retries", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "raced.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    scriptWrites(server, {
      // First an answer the device cannot read, which is counted, so the
      // count below is one that moves on this item.
      create: [
        { kind: "json", status: 200, body: "not an answer" },
        answers.ancestorUnavailable(current, 0),
      ],
      read: [
        { kind: "drop" },
        answers.serverFault(),
        answers.rateLimited(),
        theirs,
      ],
    });
    const counted = await device.drain();
    expect(counted.ok, JSON.stringify(counted)).toBe(true);
    if (!counted.ok) return;
    expect(
      [counted.value.verdicts[0]?.verdict, counted.value.verdicts[0]?.refusals],
      "an answer the device could not read was not counted, so a count that stays put below says nothing",
    ).toEqual([null, 1]);
    const reads = () =>
      server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${THEIRS}`,
      ).length;
    for (const [attempt, waited] of [
      ["a dropped connection", null],
      ["a 503", null],
      ["a 429", 2],
    ] as const) {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok) return;
      expect(
        (await queueOf(device)).map((row) => [row.verdict, row.refusals]),
        `the original receipt changed on ${attempt} while its fresh read was retried`,
      ).toEqual([["refused", 1]]);
      expect(drained.value.retry_after_seconds).toBe(waited);
    }
    expect(reads()).toBe(3);
    const landed = await device.drain();
    expect(landed.ok, JSON.stringify(landed)).toBe(true);
    if (!landed.ok) return;
    expect((await queueOf(device))[0]?.verdict).toBe("refused");
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ),
    ).toHaveLength(2);
    expect((await device.get(THEIRS)).ok).toBe(true);
  });

  it("expires the copy without changing a settled receipt when the landed read loses its credential", async () => {
    const THEIRS = "01a00000-0000-7000-8000-0000000000c8";
    const current = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "raced.md",
      type: "core.note",
    };
    const refusedKey = await hydratedHarness("queue-landed-read-401", {
      items: held(),
    });
    try {
      const again = await refusedKey.device.create({
        type: "core.note",
        properties: { title: "mine", body: "mine" },
        source: "notes",
        sourceId: "raced.md",
        version: 0,
      });
      const behind = await refusedKey.device.update(HELD.id, {
        properties: { title: "held, edited" },
        version: HELD.version,
      });
      expect(again.ok && behind.ok).toBe(true);
      scriptWrites(refusedKey.server, {
        create: [answers.ancestorUnavailable(current, 0)],
        read: [answers.unauthorized()],
      });
      const stopped = await refusedKey.device.drain();
      expect(stopped.ok).toBe(false);
      if (!stopped.ok) expect(stopped.refusal.code).toBe("copy_expired");
      expect(
        refusedKey.server.requests.filter(
          (request) => request.method === "PATCH",
        ),
        "a write went out behind a refused credential",
      ).toEqual([]);
      const queued = await queueOf(refusedKey.device);
      expect(queued.map((row) => [row.kind, row.verdict, row.reason])).toEqual([
        ["create_item", "refused", "ancestor_unavailable"],
        ["update_item", null, null],
      ]);
    } finally {
      await refusedKey.stop();
    }
  });

  it("refuses a create whose natural key names an item somebody trashed, and forgets its item", async () => {
    // The server acknowledges such a create with the item in the bin and
    // writes nothing (`versions/create-trashed-version`).
    const BINNED = "01a00000-0000-7000-8000-0000000000b1";
    harness = await hydratedHarness("queue-create-onto-trashed");
    const { device, server } = harness;
    const door = new FolderDoor([
      [
        BINNED,
        {
          properties: { title: "binned", body: "theirs" },
          source: "notes",
          source_id: "binned.md",
          type: "core.note",
          version: 3,
          trashed: true,
        },
      ],
    ]);
    scriptWrites(server, {
      create: [
        (request) => door.create(JSON.parse(request.body) as DoorCreate).answer,
      ],
      read: [(request) => door.read(request.pathname.split("/").at(-1) ?? "")],
    });
    // The witness: a create under a key that names nothing lands, so the
    // refusal below is the bin's and not the door's.
    const control = await device.create({
      type: "core.note",
      properties: { title: "free", body: "mine" },
      source: "notes",
      sourceId: "free.md",
    });
    const onto = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "binned.md",
    });
    expect(control.ok && onto.ok).toBe(true);
    if (!control.ok || !onto.ok) return;
    expect(
      (await device.get(onto.value.item_id ?? "")).ok,
      "the item the create was queued as was not held before the drain, so its absence after says nothing",
    ).toBe(true);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((entry) => [entry.verdict, entry.reason]),
      "a create the server acknowledged and did not write was taken as accepted, so what it carried is dropped with nothing saying so",
    ).toEqual([
      ["accepted", null],
      ["refused", "trashed"],
    ]);
    expect(
      drained.value.verdicts.at(-1)?.refusal?.trashed,
      "a create refused for an item in the bin did not say the item is in the bin",
    ).toBe(true);
    const queued = await queueOf(device);
    expect(
      queued.map((row) => [row.verdict, row.reason]).at(-1),
      "the queue keeps a different reason than the drain reported",
    ).toEqual(["refused", "trashed"]);
    expect(
      server.requests.some(
        (request) =>
          request.method === "GET" &&
          request.pathname === `/items/${onto.value.item_id ?? ""}`,
      ),
      "the item was let go without the read that finds the server holds no such item",
    ).toBe(true);
    const held = await device.get(onto.value.item_id ?? "");
    expect(
      held.ok,
      "the copy still holds the item the refused create was queued as",
    ).toBe(false);
    expect(door.rows.get(BINNED)?.properties.body).toBe("theirs");
  });

  it("refuses the writes behind a landed create that would take from the item, and sends those that add", async () => {
    // Each was made against the item this device created. On the item another
    // device made, one that replaces, removes or moves its state would do
    // to that device's item what was meant for this one; one that adds
    // takes nothing away.
    const OTHER = { id: "01a00000-0000-7000-8000-00000000000b", version: 1 };
    const THEIRS = "01a00000-0000-7000-8000-0000000000c7";
    harness = await hydratedHarness("queue-landed-takes", {
      items: { "core.note": [{ item: { id: OTHER.id, version: 1 } }] },
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "raced.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const queued = {
      tag: await device.addTag(local, "kept"),
      edge: await device.createEdge({
        source: OTHER.id,
        target: local,
        type: "references",
      }),
      replaced: await device.replaceTags(local, ["only"]),
      untagged: await device.removeTag(local, "theirs"),
      extension: await device.writeExtension(local, "app.test", { a: 1 }),
      unextended: await device.deleteExtension(local, "app.test"),
      archived: await device.transitionItem(local, "archived"),
      deleted: await device.deleteItem(local),
      restored: await device.restoreItem(local),
    };
    for (const [name, write] of Object.entries(queued)) {
      expect(write.ok, `${name}: ${JSON.stringify(write)}`).toBe(true);
    }
    const idOf = (write: (typeof queued)[keyof typeof queued]) =>
      write.ok ? write.value.id : "";
    scriptWrites(server, {
      create: [
        answers.ancestorUnavailable(
          {
            id: THEIRS,
            version: 1,
            properties: { title: "theirs", body: "theirs" },
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: "raced.md",
            type: "core.note",
          },
          0,
        ),
      ],
      read: [
        answers.updated(
          wireItem({
            id: THEIRS,
            version: 1,
            properties: { title: "theirs", body: "theirs" },
            source: "notes",
            source_id: "raced.md",
          }),
          ["theirs"],
        ),
      ],
      tags: [{ kind: "json", status: 200, body: {} }],
      edges: [edgeCreateDoor(server)],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    const verdictOf = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id)?.verdict;
    expect(
      [verdictOf(idOf(queued.tag)), verdictOf(idOf(queued.edge))],
      "a write that only adds to the item did not follow the create onto it",
    ).toEqual(["accepted", "accepted"]);
    expect(
      [
        verdictOf(idOf(queued.replaced)),
        verdictOf(idOf(queued.untagged)),
        verdictOf(idOf(queued.extension)),
        verdictOf(idOf(queued.unextended)),
        verdictOf(idOf(queued.archived)),
        verdictOf(idOf(queued.deleted)),
        verdictOf(idOf(queued.restored)),
      ],
      "a write that takes from the item went to another device's item",
    ).toEqual(Array(7).fill("refused"));
    // Only the tag and the edge went out after the create.
    expect(
      server.requests
        .filter(isWrite)
        .map((request) => `${request.method} ${request.pathname}`),
    ).toEqual(["POST /items", `POST /items/${THEIRS}/tags`, "POST /edges"]);
    // And the copy holds the other device's item as it is, not deleted.
    const holding = await device.get(THEIRS);
    expect(holding.ok && holding.value.state).toBe("active");
  });

  // The second create's edge only adds to the item another device made, so it
  // follows the first create there, naming that item in its edges.
  async function drawnToLanded(
    name: string,
    landing: (theirs: {
      id: string;
      version: number;
      properties: Record<string, unknown>;
      source: string;
      source_id: string;
    }) => Answer,
  ) {
    const THEIRS = "01a00000-0000-7000-8000-0000000000c8";
    harness = await hydratedHarness(name, {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "raced.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const drawn = await device.create({
      type: "core.note",
      properties: { title: "drawn", body: "drawn" },
      edges: { references: [local] },
    });
    expect(drawn.ok, JSON.stringify(drawn)).toBe(true);
    if (!drawn.ok) return;
    const DRAWN = drawn.value.item_id ?? "";
    const theirs = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      source: "notes",
      source_id: "raced.md",
    };
    scriptWrites(server, {
      create: [
        landing(theirs),
        answers.created(
          wireItem({
            id: DRAWN,
            properties: { title: "drawn", body: "drawn" },
            edges: {
              references: {
                data: [
                  wireEdge({
                    id: "01a00000-0000-7000-8000-0000000000e8",
                    from_id: DRAWN,
                    to_id: THEIRS,
                    edge_type: "references",
                  }),
                ],
                next_cursor: null,
              },
            },
          }),
        ),
      ],
      read: [answers.updated(wireItem(theirs))],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.find((entry) => entry.id === drawn.value.id)
        ?.verdict,
      "a create drawn to the landed create did not follow it onto the item",
    ).toBe("accepted");
    const sent = server.requests
      .filter(isWrite)
      .map((request) => JSON.parse(request.body) as { edges?: unknown });
    expect(sent.map((body) => body.edges)).toEqual([
      undefined,
      { references: [THEIRS] },
    ]);
    // The copy holds the server's edge to the item, and none to the minted id.
    const edges = await device.edgesTo(THEIRS);
    expect(edges.ok && edges.value.map((edge) => edge.from_id)).toEqual([
      DRAWN,
    ]);
    const stale = await device.edgesTo(local);
    expect(stale.ok ? stale.value : stale).toEqual([]);
  }

  it("sends a create drawn to a create accepted onto another item onto that item, with its edge", async () => {
    await drawnToLanded("queue-landed-accepted-create-edge", (theirs) =>
      answers.upserted(wireItem(theirs)),
    );
  });

  it("sends a create drawn to a create refused naming another item onto that item, with its edge", async () => {
    await drawnToLanded("queue-landed-refused-create-edge", (theirs) =>
      answers.ancestorUnavailable(
        {
          ...theirs,
          tier: "library",
          occurred_at: "2026-01-01T00:00:00.000Z",
          type: "core.note",
        },
        0,
      ),
    );
  });

  it("holds a write still waiting behind a landed create on the item it landed on", async () => {
    // The tag waited on the create and follows it onto the item another
    // device made; its own answer has not come, so a read of that item shows
    // it laid over the item as the server holds it (`queue-and-verdicts/landed-waiting-laid-over`), rather than the tag seeming gone until it lands.
    const THEIRS = "01a00000-0000-7000-8000-0000000000c6";
    harness = await hydratedHarness("queue-landed-waiting-tag", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "raced.md",
      version: 0,
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    expect((await device.addTag(created.value.item_id ?? "", "kept")).ok).toBe(
      true,
    );
    const theirs = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      source: "notes",
      source_id: "raced.md",
    };
    scriptWrites(server, {
      create: [
        answers.ancestorUnavailable(
          {
            id: THEIRS,
            version: 1,
            properties: theirs.properties,
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: "raced.md",
            type: "core.note",
          },
          0,
        ),
      ],
      read: [answers.updated(wireItem(theirs))],
      tags: [answers.serverFault()],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    // The witness: the tag went to that item and was not answered.
    expect(
      server.requests.some(
        (request) =>
          request.method === "POST" &&
          request.pathname === `/items/${THEIRS}/tags`,
      ),
    ).toBe(true);
    expect(
      (await queueOf(device)).filter(
        (row) => row.kind === "add_tag" && row.verdict === null,
      ),
    ).toHaveLength(1);
    const holding = await device.get(THEIRS);
    expect(holding.ok, JSON.stringify(holding)).toBe(true);
    expect(
      holding.ok && holding.value.tags,
      "a tag still waiting was not laid over the item the create landed on",
    ).toContain("kept");
  });

  it("moves the copy onto the item a create was answered with only at the read after it, though a catch-up brought that item first", async () => {
    const LANDED = "01a00000-0000-7000-8000-0000000000f5";
    harness = await startHarness("queue-landed-after-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: held() });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    // The hydration's head read answers once more, then `stream` does.
    let stream: Answer = copyHeadRead("10");
    server.copyAnswer("GET", "/events", () => stream);
    expect((await device.catchUp()).ok).toBe(true);
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "caught.md",
    });
    if (!created.ok) throw new Error(JSON.stringify(created));
    const local = created.value.item_id ?? "";
    const tagged = await device.addTag(local, "mine");
    if (!tagged.ok) throw new Error(JSON.stringify(tagged));
    const landed = wireItem({
      id: LANDED,
      version: 1,
      properties: { title: "mine", body: "mine" },
      source: "notes",
      source_id: "caught.md",
    });
    let readable = false;
    scriptWrites(server, {
      create: [answers.upserted(landed)],
      read: [() => (readable ? answers.updated(landed) : answers.dropped())],
      tags: [{ kind: "json", status: 200, body: {} }],
    });
    expect((await device.drain()).ok).toBe(true);
    const { edges: _edges, ...row } = landed;
    stream = copyReplay("11", [copyItemEvent("11", "item.created", row)]);
    expect((await device.catchUp()).ok).toBe(true);
    // The witness: the catch-up brought the item the create landed on.
    expect((await device.get(LANDED)).ok).toBe(true);
    expect(
      (await device.get(local)).ok,
      "a catch-up stood in for the read the create's answer waits on, and the copy moved without it",
    ).toBe(true);
    expect(
      (await queueOf(device)).find((write) => write.id === tagged.value.id)
        ?.item_id,
    ).toBe(local);
    readable = true;
    expect((await device.drain()).ok).toBe(true);
    expect((await device.get(local)).ok).toBe(false);
    expect(
      server.requests
        .filter((request) => request.method === "POST" && isWrite(request))
        .map((request) => request.pathname),
      "the tag waiting on the create did not follow it onto the item it landed on",
    ).toEqual(["/items", `/items/${LANDED}/tags`]);
  });

  it("sends a create carrying a natural key without the id it minted, and holds the item the answer names", async () => {
    harness = await hydratedHarness("queue-keyed-create-id", { items: held() });
    const { device, server } = harness;
    const keyed = await device.create({
      type: "core.note",
      properties: { title: "keyed", body: "keyed" },
      source: "notes",
      sourceId: "fresh.md",
    });
    const plain = await device.create({
      type: "core.note",
      properties: { title: "plain", body: "plain" },
    });
    expect(keyed.ok && plain.ok).toBe(true);
    if (!keyed.ok || !plain.ok) return;
    const local = keyed.value.item_id ?? "";
    expect(
      (
        await device.update(local, {
          properties: { title: "keyed, edited" },
          version: 0,
        })
      ).ok,
    ).toBe(true);

    // The server's rules: a create naming an id is written under it, and one
    // naming none is given an id the server mints.
    const minted = "01a00000-0000-7000-8000-0000000000f1";
    const currentRows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      read: [
        (request) => {
          const row = currentRows.get(request.pathname.split("/").at(-1) ?? "");
          return row === undefined
            ? refusal(404, "item_not_found", "No such item")
            : answers.updated(row);
        },
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            id?: string;
            properties: Record<string, unknown>;
            source?: string;
            source_id?: string;
          };
          const currentRow = wireItem({
            id: sent.id ?? minted,
            properties: sent.properties,
            ...(sent.source === undefined ? {} : { source: sent.source }),
            source_id: sent.source_id ?? null,
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.created(currentRow);
        },
      ],
      update: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            version: number;
            properties: Record<string, unknown>;
          };
          const currentRow = wireItem({
            id: request.pathname.split("/").at(-1) ?? "",
            version: sent.version + 1,
            properties: sent.properties,
            source: "notes",
            source_id: "fresh.md",
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.updated(currentRow);
        },
      ],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.find((entry) => entry.kind === "create_item")
        ?.item_id,
      "the drain reported the keyed create under the id minted here, which names nothing once the copy has moved",
    ).toBe(minted);

    const bodies = server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      )
      .map((request) => JSON.parse(request.body) as Record<string, unknown>);
    const keyedBody = bodies.find((body) => body.source_id === "fresh.md");
    expect(keyedBody, "the keyed create was never sent").toBeDefined();
    expect(
      "id" in (keyedBody ?? {}),
      "a create carrying a natural key named the id minted here, which the server refuses wherever that key already names an item",
    ).toBe(false);
    // The witness: a create with no natural key still names the id minted
    // here, so the absence above is about the key.
    expect(
      bodies.find((body) => body.source_id === undefined)?.id,
      "a create with no natural key did not carry the id minted here",
    ).toBe(plain.value.item_id);

    expect(
      (await device.get(local)).ok,
      "the copy still holds the item under the id minted here, which the server never had",
    ).toBe(false);
    const landed = await device.get(minted);
    expect(
      landed.ok,
      "the copy does not hold the item under the id the server answered with",
    ).toBe(true);
    const edit = server.requests.find((request) => request.method === "PATCH");
    expect(
      edit?.pathname,
      "the edit waiting on the create went to the id minted here",
    ).toBe(`/items/${minted}`);
    expect(
      (JSON.parse(edit?.body ?? "{}") as { version?: number }).version,
    ).toBe(1);
  });

  it("sends an edit of its own unanswered create based on the version that create was answered with", async () => {
    harness = await hydratedHarness("queue-rebase-own-create", {
      items: held(),
    });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "the body" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    const id = note.value.item_id ?? "a";
    expect(
      (
        await device.update(id, {
          properties: { title: "edited here" },
          version: 0,
        })
      ).ok,
    ).toBe(true);
    // The control: an edit based on a version the server issued.
    expect(
      (
        await device.update(HELD.id, {
          properties: { title: "held, edited" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);

    acceptCreates(harness);
    const currentRows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      read: [
        (request) => {
          const row = currentRows.get(request.pathname.split("/").at(-1) ?? "");
          return row === undefined
            ? refusal(404, "item_not_found", "No such item")
            : answers.updated(row);
        },
      ],
      update: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            version: number;
            properties: Record<string, unknown>;
          };
          const target = request.pathname.split("/").at(-1) ?? "";
          const currentRow = wireItem({
            id: target,
            version: sent.version + 1,
            properties: sent.properties,
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.updated(currentRow);
        },
      ],
    });
    const drained = await device.drain();
    expect(drained.ok).toBe(true);

    const sentVersion = (target: string): unknown =>
      (
        JSON.parse(
          server.requests.find(
            (request) =>
              request.method === "PATCH" &&
              request.pathname === `/items/${target}`,
          )?.body ?? "{}",
        ) as { version?: unknown }
      ).version;
    expect(
      sentVersion(id),
      "an edit of the device's own create went out based on the placeholder the copy held, a version the server never mints and holds no snapshot of, so it is blocked though everything it was based on was the device's own",
    ).toBe(1);
    expect(
      sentVersion(HELD.id),
      "an edit based on a version the server issued was sent on some other version",
    ).toBe(HELD.version);
  });

  it("sends an edit of its own unanswered edge based on the version that edge was answered with", async () => {
    harness = await hydratedHarness("queue-rebase-own-edge", { items: held() });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "the other end", body: "the other end" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    const target = note.value.item_id ?? "a";
    const link = await device.createEdge({
      source: HELD.id,
      target,
      type: "references",
    });
    expect(link.ok).toBe(true);
    if (!link.ok) return;
    const edgeId = link.value.edge_id ?? "e";
    expect(
      (
        await device.updateEdge(edgeId, {
          properties: { weight: 2 },
          version: 0,
        })
      ).ok,
    ).toBe(true);

    server.copyAnswer(
      "GET",
      `/edges/${edgeId}`,
      writeAnswers.edge(
        { id: edgeId, from_id: HELD.id, to_id: target, version: 1 },
        200,
      ),
      writeAnswers.edge(
        {
          id: edgeId,
          from_id: HELD.id,
          to_id: target,
          version: 2,
          properties: { weight: 2 },
        },
        200,
      ),
    );
    acceptCreates(harness);
    server.answer(
      "POST",
      "/edges",
      writeAnswers.edge({
        id: edgeId,
        from_id: HELD.id,
        to_id: target,
        version: 1,
      }),
    );
    server.answer(
      "PATCH",
      /^\/edges\/[^/]+$/,
      writeAnswers.edge(
        {
          id: edgeId,
          from_id: HELD.id,
          to_id: target,
          version: 2,
          properties: { weight: 2 },
        },
        200,
      ),
    );
    expect((await device.drain()).ok).toBe(true);

    const patch = server.requests.find(
      (request) =>
        request.method === "PATCH" && request.pathname === `/edges/${edgeId}`,
    );
    expect(
      patch,
      "the edit of the device's own edge was never sent, so nothing below is about the version it went on",
    ).toBeDefined();
    expect(
      (JSON.parse(patch?.body ?? "{}") as { version?: unknown }).version,
      "an edit of the device's own edge went out based on the placeholder the copy held, a version the server never mints",
    ).toBe(1);
  });

  it("keeps a waiting write through the reconcile of a refused one", async () => {
    harness = await hydratedHarness("queue-overlay-reconcile", {
      items: held(),
    });
    const { device, server } = harness;
    expect((await device.addTag(HELD.id, "refused-here")).ok).toBe(true);
    expect(
      (
        await device.update(HELD.id, {
          properties: { title: "edited, waiting" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    // The witness: the queued tag is on the item, so its going is the
    // reconcile's doing.
    const queued = await device.get(HELD.id);
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    expect(queued.value.tags).toContain("refused-here");
    scriptWrites(server, {
      tags: [refusal(400, "validation_error", "not a tag this server takes")],
      update: [answers.serverFault()],
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: HELD.version,
            properties: { title: "held", body: "held" },
          }),
        ),
      ],
    });
    const readBack = () =>
      server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${HELD.id}`,
      ).length;
    const readsBefore = readBack();
    expect((await device.drain()).ok).toBe(true);
    expect(readBack() - readsBefore, "the refused tag was not read back").toBe(
      1,
    );

    const read = await device.get(HELD.id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    // The refusal was reconciled, so the item took the server's copy and lost
    // the refused tag.
    expect(
      read.value.tags,
      "the refused tag was not reconciled away, so nothing here is about a reconcile",
    ).not.toContain("refused-here");
    expect(
      read.value.properties.title,
      "the reconcile of a refused write erased an edit still waiting behind it",
    ).toBe("edited, waiting");
  });

  it("keeps a waiting edge edit through the answer to the edge's create", async () => {
    harness = await hydratedHarness("queue-overlay-edge-answer", {
      items: held(),
    });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "the other end", body: "the other end" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    const target = note.value.item_id ?? "a";
    const link = await device.createEdge({
      source: HELD.id,
      target,
      type: "references",
    });
    expect(link.ok).toBe(true);
    if (!link.ok) return;
    const edgeId = link.value.edge_id ?? "e";
    expect(
      (
        await device.updateEdge(edgeId, {
          properties: { weight: 2 },
          version: 0,
        })
      ).ok,
    ).toBe(true);

    server.copyAnswer(
      "GET",
      `/edges/${edgeId}`,
      writeAnswers.edge(
        { id: edgeId, from_id: HELD.id, to_id: target, version: 1 },
        200,
      ),
    );
    acceptCreates(harness);
    server.answer("POST", "/edges", {
      kind: "json",
      status: 201,
      body: { edge: edgeRow(edgeId, HELD.id, target, 1) },
    });
    server.answer("PATCH", /^\/edges\/[^/]+$/, answers.serverFault());
    expect((await device.drain()).ok).toBe(true);

    const edges = await device.edgesFrom(HELD.id);
    expect(edges.ok).toBe(true);
    if (!edges.ok) return;
    const edge = edges.value.find((held) => held.id === edgeId);
    // The witness: the create's answer was adopted.
    expect(
      edge?.version,
      "the edge's answer was not adopted, so nothing here is about laying an edit over it",
    ).toBe(1);
    expect(
      edge?.properties.weight,
      "the answer to the edge's create erased the edit still waiting on it",
    ).toBe(2);
  });

  it("keeps a blocked write through a re-hydration", async () => {
    harness = await hydratedHarness("queue-overlay-rehydrate-blocked", {
      items: held(),
    });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made, then blocked", body: "blocked" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    scriptWrites(server, { create: [answers.unauthorized()] });
    expect((await device.drain()).ok).toBe(true);
    const queued = await queueOf(device);
    expect(
      queued.map((row) => [row.verdict, row.reason]),
      "the create was not blocked, so nothing here is about a blocked write",
    ).toEqual([["blocked", "credential_refused"]]);

    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const own = await device.get(note.value.item_id ?? "a");
    expect(
      own.ok,
      "a re-hydration dropped a create that is blocked and waiting for a release",
    ).toBe(true);
  });

  it("keeps the writes it has not had answered through a re-hydration", async () => {
    const rows = held();
    harness = await hydratedHarness("queue-overlay-rehydrate", { items: rows });
    const { device } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    const made = note.value.item_id ?? "a";
    expect(
      (
        await device.update(HELD.id, {
          properties: { title: "edited here" },
          version: HELD.version,
        })
      ).ok,
    ).toBe(true);
    expect((await device.addTag(HELD.id, "favorite")).ok).toBe(true);
    const link = await device.createEdge({
      source: HELD.id,
      target: made,
      type: "references",
    });
    expect(link.ok).toBe(true);
    if (!link.ok) return;
    const edgeId = link.value.edge_id ?? "e";
    expect(
      (
        await device.updateEdge(edgeId, {
          properties: { weight: 4 },
          version: 0,
        })
      ).ok,
    ).toBe(true);

    // The server has since moved the held item on elsewhere, and nothing the
    // hydration pulls answers any of the writes above.
    rows["core.note"] = [
      {
        item: {
          id: HELD.id,
          version: HELD.version + 1,
          properties: { title: "held", body: "changed elsewhere" },
        },
      },
    ];
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);

    const read = await device.get(HELD.id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    // The witness: the hydration took the server's item, so what follows is
    // about writes laid over a refilled copy and not a copy nothing touched.
    expect(
      read.value.properties.body,
      "the re-hydration did not take the server's item, so nothing here is about a refilled copy",
    ).toBe("changed elsewhere");
    expect(read.value.version).toBe(HELD.version + 1);
    expect(
      read.value.properties.title,
      "the re-hydration erased an edit still in the queue, so the copy shows the write as undone while the queue still sends it",
    ).toBe("edited here");
    expect(
      read.value.tags,
      "the re-hydration erased a tag still in the queue, and its answer carries no item to put it back",
    ).toEqual(["favorite"]);

    const own = await device.get(made);
    expect(
      own.ok,
      "the re-hydration dropped an item the device created and has not had answered, so a caller told the write was queued can no longer read it",
    ).toBe(true);
    if (!own.ok) return;
    expect(own.value.properties.title).toBe("made here");
    const queued = await queueOf(device);
    expect(
      own.value.created_at,
      "the item held again after the re-hydration took the hydration's time rather than the time it was made",
    ).toBe(
      queued.find((row) => row.item_id === made && row.kind === "create_item")
        ?.queued_at,
    );
    const edges = await device.edgesFrom(HELD.id);
    expect(edges.ok).toBe(true);
    const edge = edges.ok
      ? edges.value.find((held) => held.id === edgeId)
      : undefined;
    expect(
      edge,
      "the re-hydration dropped an edge the device created and has not had answered",
    ).toBeDefined();
    expect(
      edge?.properties.weight,
      "the re-hydration erased an edit still waiting on the device's own edge",
    ).toBe(4);
    expect(
      queued.filter((row) => row.verdict === null).length,
      "the writes this case lays over the refilled copy were not left waiting",
    ).toBe(5);
  });

  it("holds no waiting edge whose from item a re-hydration left outside the slice, nor its answer", async () => {
    harness = await startHarness("queue-overlay-edge-source");
    const { server, device } = harness;
    scriptHydration(server, {
      head: "1",
      items: {
        ...held(),
        "core.event": [
          {
            item: {
              id: "meeting",
              type: "core.event",
              properties: { title: "meeting" },
            },
          },
        ],
      },
      edges: { references: [] },
    });
    const ids = async (read: Promise<{ ok: boolean; value?: unknown }>) => {
      const outcome = await read;
      expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
      return outcome.ok
        ? (outcome.value as { id: string }[]).map((edge) => edge.id)
        : [];
    };
    expect(
      (await device.hydrate(["core.note", "core.event"], "library")).ok,
    ).toBe(true);
    const fromMeeting = await device.createEdge({
      source: "meeting",
      target: HELD.id,
      type: "references",
    });
    const fromNote = await device.createEdge({
      source: HELD.id,
      target: "meeting",
      type: "references",
    });
    expect(fromMeeting.ok && fromNote.ok).toBe(true);
    if (!fromMeeting.ok || !fromNote.ok) return;
    const away = fromMeeting.value.edge_id ?? "";
    const kept = fromNote.value.edge_id ?? "";
    // The witness: the edge is held while its source is.
    expect(await ids(device.edgesFrom("meeting"))).toEqual([away]);

    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect(
      await ids(device.edgesTo(HELD.id)),
      "the re-hydration laid back an edge whose source the slice no longer holds, which nothing will keep current",
    ).toEqual([]);
    expect(
      await ids(device.edgesFrom(HELD.id)),
      "the re-hydration dropped a waiting edge whose source it still holds",
    ).toEqual([kept]);
    expect(
      (await queueOf(device))
        .filter((row) => row.kind === "create_edge")
        .map((row) => [row.edge_id, row.verdict]),
      "the edge left the queue with the copy, so a write the caller was told was queued is never sent",
    ).toEqual([
      [away, null],
      [kept, null],
    ]);

    // Along a type the slice holds whole, the source does not matter.
    expect(
      (
        await device.hydrate(["core.note"], "library", {
          edgeTypes: ["references"],
        })
      ).ok,
    ).toBe(true);
    expect(await ids(device.edgesTo(HELD.id))).toEqual([away]);

    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    scriptWrites(server, {
      edges: [edgeCreateDoor(server)],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(
      (await queueOf(device))
        .filter((row) => row.kind === "create_edge")
        .map((row) => row.verdict),
    ).toEqual(["accepted", "accepted"]);
    expect(
      await ids(device.edgesTo(HELD.id)),
      "the server's answer put back an edge whose source the copy does not hold",
    ).toEqual([]);
    expect(await ids(device.edgesFrom(HELD.id))).toEqual([kept]);
  });
});

/**
 * The reads a refusal by dependency reconciles against: the server holds no
 * item the device made and never sent, and no edge from it.
 */
function holdsNoneOfIt(harnessUnderTest: Harness): void {
  harnessUnderTest.server.copyAnswer(
    "GET",
    /^\/edges\/[^/]+$/,
    refusal(404, "edge_not_found", "No such edge"),
  );
  harnessUnderTest.server.copyAnswer(
    "GET",
    /^\/items\/[^/]+$/,
    refusal(404, "item_not_found", "no such item"),
  );
  harnessUnderTest.server.copyAnswer("GET", /^\/items\/[^/]+\/edges$/, {
    kind: "json",
    status: 200,
    body: { data: [], next_cursor: null },
  });
}

describe("an upload is a queued write", () => {
  /** An answer to `POST /blobs` naming what it was sent, or `named`. */
  function uploaded(named?: string): Responder {
    return (request) =>
      writeAnswers.uploaded(
        named ?? hashOf(request.raw),
        request.headers["content-type"] ?? "",
        request.raw.length,
      );
  }

  it("queues an upload and sends its bytes when it drains", async () => {
    harness = await hydratedHarness("upload-queued", { items: held() });
    const { device, server } = harness;
    const bytes = Buffer.from("a note, as bytes\n");
    const file = fileOf("note.txt", bytes);
    const queued = await device.putBlob(file, "text/plain");
    expect(
      queued.ok,
      `the device could not queue an upload: ${JSON.stringify(queued)}`,
    ).toBe(true);
    if (!queued.ok) return;
    expect(queued.value.kind).toBe("upload_blob");
    expect(
      queued.value.blob,
      "the upload does not name the bytes it carries, so nothing can ask what is outstanding for them",
    ).toBe(hashOf(bytes));
    expect(queued.value.verdict).toBeNull();
    // An empty file is refused where it is asked for, since the server holds
    // no empty blob; the upload above is the witness that files are taken.
    const empty = await device.putBlob(fileOf("empty.txt", ""));
    expect(
      empty.ok,
      "an empty file was queued as an upload the server will refuse",
    ).toBe(false);
    if (!empty.ok) expect(empty.refusal.code).toBe("invalid");
    expect((await queueOf(device)).map((row) => row.kind)).toEqual([
      "upload_blob",
    ]);

    // The bytes were held when the upload was queued: the file the person
    // named is gone before the drain, and the upload still sends them.
    rmSync(file);
    acceptUploads(harness.server);
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts[0]?.verdict,
      `the upload was not answered: ${JSON.stringify(drained.value)}`,
    ).toBe("accepted");
    expect(
      drained.value.verdicts[0]?.refusals,
      "the hash an upload's door answers was read as an answer the device cannot read",
    ).toBe(0);
    const sent = server.requests.find(
      (request) => request.method === "POST" && request.pathname === "/blobs",
    );
    expect(
      sent?.raw,
      "the upload did not send the bytes it was queued with",
    ).toEqual(bytes);
    expect(sent?.headers["content-type"]).toBe("text/plain");
    expect(
      sent?.headers.authorization,
      "the upload went without the credential, so the server refuses every one",
    ).toBe(`Bearer ${KEY}`);
  });

  it("names an upload's bytes in the queue and never holds them", async () => {
    harness = await hydratedHarness("upload-named-not-held", { items: held() });
    const { device } = harness;
    const marker = "upload-bytes-f3a9c1e7";
    const bytes = Buffer.from(`${marker}\n`);
    const queued = await device.putBlob(fileOf("note.txt", bytes));
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    // Nowhere in the store at all, in any table, before anything else put
    // the text there: the file and its log, read as bytes.
    const inTheStore = () =>
      [device.store, `${device.store}-wal`]
        .filter((path) => existsSync(path))
        .some((path) => readFileSync(path).includes(marker));
    expect(
      inTheStore(),
      "the upload's bytes are somewhere in the store itself",
    ).toBe(false);
    // Beside it, a create whose body carries the same text, so the scans
    // below are shown to find what the store does hold.
    const control = await device.create({
      type: "core.note",
      properties: { title: "control", body: marker },
    });
    expect(control.ok, JSON.stringify(control)).toBe(true);
    if (!control.ok) return;

    // What each queue row holds, read from the store itself: the queue's
    // own report is a projection, and bytes could sit in a column it leaves
    // out.
    const store = new DatabaseSync(device.store, { readOnly: true });
    let rows: Array<Record<string, unknown>>;
    try {
      rows = store.prepare("SELECT * FROM queue").all() as Array<
        Record<string, unknown>
      >;
    } finally {
      store.close();
    }
    const encodings = [
      marker,
      bytes.toString("base64"),
      bytes.toString("hex"),
      Buffer.from(marker).toString("base64"),
    ];
    const holdsTheBytes = (row: Record<string, unknown>) =>
      Object.values(row).some((value) =>
        value instanceof Uint8Array
          ? Buffer.from(value).includes(bytes) ||
            Buffer.from(value).includes(marker)
          : typeof value === "string" &&
            encodings.some((encoded) => value.includes(encoded)),
      );
    const rowOf = (id: string) => rows.find((row) => row.id === id);
    const upload = rowOf(queued.value.id);
    expect(
      upload,
      "the upload is not a row of the queue table, so nothing here reads it",
    ).toBeDefined();
    if (upload === undefined) return;
    expect(
      holdsTheBytes(rowOf(control.value.id) ?? {}),
      "the scan did not find text a create's item holds, so it cannot find bytes either",
    ).toBe(true);
    expect(
      inTheStore(),
      "the store scan did not find text a create put in the store",
    ).toBe(true);
    // What the item carries is the name and the type, and nothing else.
    expect(
      JSON.parse(String(upload.payload)),
      "the upload's payload carries something besides the bytes' name and type",
    ).toEqual({ hash: hashOf(bytes), mime_type: "text/plain" });
    expect(upload.blob).toBe(hashOf(bytes));
    expect(
      holdsTheBytes(upload),
      "the upload's queue row holds the bytes themselves, so a queue of photos is a copy of every photo in the store",
    ).toBe(false);
    // Where they are held: beside the store, under their hash.
    expect(
      readFileSync(
        `${device.store}.blobs/${hashOf(bytes).slice("sha256:".length)}`,
      ),
    ).toEqual(bytes);
  });

  it("attaches a file as an upload, a file item and an edge, each waiting on the one before", async () => {
    harness = await hydratedHarness("upload-attach", { items: held() });
    const { device, server } = harness;
    const bytes = Buffer.from("%PDF-1.7 a scan\n");
    const attached = await device.attach(HELD.id, fileOf("scan.pdf", bytes));
    expect(
      attached.ok,
      `the device could not attach a file: ${JSON.stringify(attached)}`,
    ).toBe(true);
    if (!attached.ok) return;
    const { upload, item, edge } = attached.value;
    expect([upload, item, edge].map((row) => row.kind)).toEqual([
      "upload_blob",
      "create_item",
      "create_edge",
    ]);
    expect(
      item?.depends_on,
      "the file item does not wait on its upload, so it can reach the server naming bytes the server has never been sent",
    ).toEqual([upload?.id]);
    expect(
      edge?.depends_on,
      "the edge does not wait on the file item, so it can link an item the server does not hold",
    ).toContain(item?.id);

    const file = await device.get(item?.item_id ?? "");
    expect(file.ok).toBe(true);
    if (!file.ok) return;
    expect(file.value.type).toBe("core.file");
    expect(file.value.properties).toMatchObject({
      blob_ref: hashOf(bytes),
      mime_type: "application/pdf",
      title: "scan.pdf",
    });

    acceptUploads(harness.server);
    const currentRows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      read: [
        (request) => {
          const row = currentRows.get(request.pathname.split("/").at(-1) ?? "");
          return row === undefined
            ? refusal(404, "item_not_found", "No such item")
            : answers.updated(row);
        },
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            id: string;
            type: string;
            properties: Record<string, unknown>;
          };
          const currentRow = wireItem({
            id: sent.id,
            type: sent.type,
            version: 1,
            properties: sent.properties,
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.created(currentRow);
        },
      ],
      edges: [edgeCreateDoor(server)],
    });
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((entry) => entry.verdict),
      `the three writes were not each answered: ${JSON.stringify(drained.value)}`,
    ).toEqual(["accepted", "accepted", "accepted"]);
    const order = server.requests
      .filter((request) => request.method === "POST")
      .map((request) => request.pathname);
    expect(
      order,
      "the writes went out of order, so the server met a file item naming bytes it did not hold, or an edge to an item it did not hold",
    ).toEqual(["/blobs", "/items", "/edges"]);
    const link = JSON.parse(
      server.requests.find((request) => request.pathname === "/edges")?.body ??
        "{}",
    ) as Record<string, unknown>;
    expect(link).toMatchObject({
      from_id: item?.item_id,
      to_id: HELD.id,
      edge_type: "attached-to",
    });
  });

  it("types an added file by its extension, whatever its case, where it is told nothing", async () => {
    harness = await hydratedHarness("upload-defaults", { items: held() });
    const { device } = harness;
    for (const [name, mime, type] of [
      [
        "report.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "core.file",
      ],
      [
        "SHEET.XLSX",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "core.file",
      ],
      ["Photo.JPG", "image/jpeg", "core.file.image"],
      ["page.html", "text/html", "core.file.webpage"],
      ["OLD.HTM", "text/html", "core.file.webpage"],
      ["blob.unknown", "application/octet-stream", "core.file"],
    ] as const) {
      const added = await device.addFile(fileOf(name, `bytes of ${name}\n`));
      expect(added.ok, JSON.stringify(added)).toBe(true);
      if (!added.ok) continue;
      const file = await device.get(added.value[1]?.item_id ?? "");
      expect(
        file.ok && [file.value.type, file.value.properties.mime_type],
        `${name} was typed otherwise`,
      ).toEqual([type, mime]);
    }
  });

  it("types an added file by the MIME type it is told, whatever its kind, parameter and case", async () => {
    harness = await hydratedHarness("upload-mime-kinds", {
      items: held(),
      registered: MEDIA_FILE_TYPES,
    });
    const { device } = harness;
    for (const [mime, type] of [
      ["image/png", "core.file.image"],
      ["IMAGE/WEBP", "core.file.image"],
      ["audio/mpeg", "core.file.audio"],
      ["Audio/Ogg", "core.file.audio"],
      ["video/mp4", "core.file.video"],
      ["VIDEO/WEBM", "core.file.video"],
      ["text/html", "core.file.webpage"],
      ["TEXT/HTML", "core.file.webpage"],
      ["text/html; charset=utf-8", "core.file.webpage"],
      ["application/xhtml+xml", "core.file.webpage"],
      ["Application/XHTML+XML; charset=UTF-8", "core.file.webpage"],
      ["text/plain", "core.file"],
      ["text/plain; charset=utf-8", "core.file"],
      ["application/pdf", "core.file"],
      ["application/octet-stream", "core.file"],
    ] as const) {
      const added = await device.addFile(
        fileOf("told.bin", `bytes ${mime}\n`),
        {
          mimeType: mime,
        },
      );
      expect(added.ok, `${mime}: ${JSON.stringify(added)}`).toBe(true);
      if (!added.ok) continue;
      const file = await device.get(added.value[1]?.item_id ?? "");
      expect(file.ok && file.value.type, `${mime} was typed otherwise`).toBe(
        type,
      );
    }
  });

  it("adds a file as an upload and a file item, linked to nothing", async () => {
    harness = await hydratedHarness("upload-add", { items: held() });
    const { device, server } = harness;
    const bytes = Buffer.from("PK\u0003\u0004 a novel\n");
    const added = await device.addFile(fileOf("novel.epub", bytes));
    expect(
      added.ok,
      `the device could not add a file: ${JSON.stringify(added)}`,
    ).toBe(true);
    if (!added.ok) return;
    const [upload, item] = added.value;
    expect(added.value.map((row) => row.kind)).toEqual([
      "upload_blob",
      "create_item",
    ]);
    expect(
      item?.depends_on,
      "the file item does not wait on its upload, so it can reach the server naming bytes the server has never been sent",
    ).toEqual([upload?.id]);

    const file = await device.get(item?.item_id ?? "");
    expect(file.ok).toBe(true);
    if (!file.ok) return;
    expect(file.value.type).toBe("core.file");
    expect(
      file.value.properties,
      "an EPUB was sent as bytes of no known kind",
    ).toMatchObject({
      blob_ref: hashOf(bytes),
      mime_type: "application/epub+zip",
      title: "novel.epub",
    });

    acceptUploads(harness.server);
    const currentRows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      read: [
        (request) => {
          const row = currentRows.get(request.pathname.split("/").at(-1) ?? "");
          return row === undefined
            ? refusal(404, "item_not_found", "No such item")
            : answers.updated(row);
        },
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            id: string;
            type: string;
            properties: Record<string, unknown>;
          };
          const currentRow = wireItem({
            id: sent.id,
            type: sent.type,
            version: 1,
            properties: sent.properties,
          });
          currentRows.set(String(currentRow.id), currentRow);
          return answers.created(currentRow);
        },
      ],
    });
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((entry) => entry.verdict),
      `the upload and the file item were not each answered: ${JSON.stringify(drained.value)}`,
    ).toEqual(["accepted", "accepted"]);
    expect(
      server.requests
        .filter((request) => request.method === "POST")
        .map((request) => request.pathname),
      "a file added on its own went out of order, or was linked to something",
    ).toEqual(["/blobs", "/items"]);
    // The witness: the same file attached queues an edge, so the device
    // links a file when asked to and the absence above is the command's.
    const attached = await device.attach(HELD.id, fileOf("novel.epub", bytes));
    expect(
      attached.ok &&
        [attached.value.upload, attached.value.item, attached.value.edge].map(
          (row) => row.kind,
        ),
    ).toEqual(["upload_blob", "create_item", "create_edge"]);
  });

  it("adds a file under the title, type, tier and tags it is given", async () => {
    harness = await hydratedHarness("upload-add-options", { items: held() });
    const { device } = harness;
    const added = await device.addFile(
      fileOf("lease.png", Buffer.from([0x89, 0x50, 0x4e, 0x47, 2])),
      {
        title: "Lease, scanned",
        type: "core.file",
        tier: "feed",
        tags: ["home", "papers"],
      },
    );
    expect(added.ok, JSON.stringify(added)).toBe(true);
    if (!added.ok) return;
    const fileId = added.value[1]?.item_id ?? "";
    const file = await device.get(fileId);
    expect(file.ok).toBe(true);
    if (!file.ok) return;
    expect(
      [
        file.value.type,
        file.value.properties.title,
        file.value.tier,
        file.value.tags,
      ],
      "a file added on its own dropped the title, type, tier or tags it was given",
    ).toEqual(["core.file", "Lease, scanned", "feed", ["home", "papers"]]);
    // The witness: with nothing given, the same file would be an image
    // named for itself, so each value above is the one asked for.
    expect(file.value.properties.mime_type).toBe("image/png");
    const tags = (await queueOf(device)).filter(
      (row) => row.kind === "add_tag",
    );
    expect(
      tags.map((row) => row.tag),
      "the tags were not queued as writes of their own",
    ).toEqual(["home", "papers"]);
    for (const row of tags) {
      expect(
        row.depends_on,
        "a tag write does not wait on the file item it belongs to",
      ).toEqual([added.value[1]?.id]);
    }
  });

  it("refuses an upload whose bytes are no longer held", async () => {
    harness = await hydratedHarness("upload-gone", { items: held() });
    const { device, server } = harness;
    const gone = Buffer.from("taken away before the drain\n");
    const kept = Buffer.from("still held\n");
    // Attached, so a file item and an edge wait on the upload that cannot go.
    expect((await device.attach(HELD.id, fileOf("gone.txt", gone))).ok).toBe(
      true,
    );
    expect((await device.putBlob(fileOf("kept.txt", kept))).ok).toBe(true);

    // Beside the store, in the folder named for it (`device/upload-copied`).
    const heldAt = `${device.store}.blobs/${hashOf(gone).slice("sha256:".length)}`;
    expect(
      existsSync(heldAt),
      "the bytes are not held beside the store, so nothing here is about bytes that went missing from there",
    ).toBe(true);
    rmSync(heldAt);

    acceptUploads(harness.server);
    holdsNoneOfIt(harness);
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    const [missing, fileItem, link, present] = drained.value.verdicts;
    expect(
      missing?.verdict,
      "an upload whose bytes are gone was not refused, so it waits forever on bytes nothing can send",
    ).toBe("refused");
    expect(missing?.reason).toContain(hashOf(gone));
    expect(
      [fileItem?.verdict, link?.verdict],
      "what waits on an upload that can never be sent was left waiting rather than refused in the same drain",
    ).toEqual(["refused", "refused"]);
    expect(
      drained.value.unsent,
      "the upload refused for its bytes, and what waited on it, were not counted as settled without being sent",
    ).toBe(3);
    // The witness: an upload whose bytes are held goes out in the same
    // drain, so the refusal is the missing bytes and not the door.
    expect(present?.verdict).toBe("accepted");
    expect(
      server.requests.filter((request) => request.pathname === "/blobs"),
      "an upload with nothing to send reached the server",
    ).toHaveLength(1);
  });

  it("leaves an upload whose held bytes cannot be opened unanswered, and says why", async () => {
    harness = await hydratedHarness("upload-unopened", { items: held() });
    const { device, server } = harness;
    const bytes = Buffer.from("held and locked for now\n");
    expect((await device.putBlob(fileOf("locked.txt", bytes))).ok).toBe(true);
    const heldAt = `${device.store}.blobs/${hashOf(bytes).slice("sha256:".length)}`;
    // First an answer naming other bytes, which is counted, so the count
    // the locked drain leaves is one that moves on this item.
    server.answer(
      "POST",
      "/blobs",
      uploaded(`sha256:${"b".repeat(64)}`),
      uploaded(),
    );
    const counted = await device.drain();
    expect(counted.ok).toBe(true);
    if (!counted.ok) return;
    expect(
      [counted.value.verdicts[0]?.verdict, counted.value.verdicts[0]?.refusals],
      "an upload answered under another name was not counted, so a count that stays put below says nothing",
    ).toEqual([null, 1]);
    chmodSync(heldAt, 0o000);
    try {
      const drained = await device.drain();
      expect(drained.ok).toBe(true);
      if (!drained.ok) return;
      expect(
        drained.value.verdicts[0]?.verdict,
        "bytes held but not opened for now were refused for good, and the file item waiting on them with them",
      ).toBeNull();
      expect(drained.value.verdicts[0]?.reason).toContain(
        "could not be opened",
      );
      expect(
        drained.value.undelivered,
        "an upload whose bytes could not be opened for now was not counted as undelivered",
      ).toBe(1);
      expect(
        drained.value.verdicts[0]?.refusals,
        "bytes that could not be opened for now were counted as a refusal the server gave",
      ).toBe(1);
      expect(
        (await queueOf(device)).map((row) => row.refusals),
        "the queue counted the bytes that could not be opened, whatever the drain reported",
      ).toEqual([1]);
    } finally {
      chmodSync(heldAt, 0o644);
    }
    // The witness: the same upload goes once the bytes can be opened.
    const again = await device.drain();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(again.value.verdicts[0]?.verdict).toBe("accepted");
  });

  it("sets an upload aside as failing_alone when its held bytes fail to open alike in three drains over five minutes, and withdraws it", async () => {
    harness = await hydratedHarness("upload-unopened-aside", {
      items: held(),
    });
    const { device, server } = harness;
    const bytes = Buffer.from("held and locked for good\n");
    expect((await device.putBlob(fileOf("locked.txt", bytes))).ok).toBe(true);
    const heldAt = `${device.store}.blobs/${hashOf(bytes).slice("sha256:".length)}`;
    chmodSync(heldAt, 0o000);
    try {
      const upload = async () => (await queueOf(device))[0];
      for (let pass = 0; pass < 3; pass += 1) {
        const drained = await device.drain();
        expect(drained.ok, JSON.stringify(drained)).toBe(true);
        expect(
          drained.ok && drained.value.undelivered,
          "bytes that could not be opened were not left for the next drain",
        ).toBe(1);
      }
      expect(
        [(await upload())?.verdict, (await upload())?.environmental_streak],
        "an upload was set aside before five minutes had passed, so a file locked for a moment is given up on",
      ).toEqual([null, 3]);

      process.env.MARFA_TEST_FAULT = `clock-offset=${6 * 60_000}`;
      let aside: Awaited<ReturnType<DeviceUnderTest["drain"]>>;
      try {
        aside = await device.drain();
      } finally {
        delete process.env.MARFA_TEST_FAULT;
      }
      expect(aside.ok, JSON.stringify(aside)).toBe(true);
      expect(
        aside.ok && [
          aside.value.answered,
          aside.value.unsent,
          aside.value.undelivered,
          aside.value.held,
          aside.value.unmade,
        ],
        "an upload that was never sent was counted as answered, or went uncounted",
      ).toEqual([0, 0, 1, 0, 0]);
      const row = await upload();
      expect(
        [row?.verdict, row?.reason],
        "an upload whose bytes could not be opened in three drains over five minutes was left with no verdict, so nothing a person does can take it from the queue",
      ).toEqual(["blocked", "failing_alone"]);
      expect(row?.last_failure?.text).toContain("could not be opened");

      const withdrawn = await device.withdraw(row?.id ?? "");
      expect(
        withdrawn.ok && withdrawn.value,
        "an upload set aside because its bytes cannot be opened was not withdrawn",
      ).toEqual([row?.id]);
      expect(await queueOf(device)).toEqual([]);
      expect(
        server.requests.filter((request) => request.pathname === "/blobs"),
        "the upload was sent though its bytes could not be opened",
      ).toEqual([]);
    } finally {
      chmodSync(heldAt, 0o644);
    }
  });

  it("refuses an attachment whose upload the server refuses, and what waits on it", async () => {
    harness = await hydratedHarness("upload-refused", { items: held() });
    const { device, server } = harness;
    expect(
      (await device.attach(HELD.id, fileOf("refused.txt", "refused bytes\n")))
        .ok,
    ).toBe(true);
    server.answer(
      "POST",
      "/blobs",
      refusal(400, "validation_error", "Empty blob"),
    );
    holdsNoneOfIt(harness);
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((entry) => [entry.kind, entry.verdict]),
    ).toEqual([
      ["upload_blob", "refused"],
      ["create_item", "refused"],
      ["create_edge", "refused"],
    ]);
    expect(
      drained.value.verdicts[0]?.reason,
      "the upload's refusal did not carry the server's code",
    ).toBe("validation_error");
    expect(
      server.requests
        .filter((request) => request.method === "POST")
        .map((request) => request.pathname),
      "a file item or an edge waiting on a refused upload was sent",
    ).toEqual(["/blobs"]);
  });

  it("attaches under the title, type and tier it is given", async () => {
    harness = await hydratedHarness("upload-attach-options", {
      items: held(),
    });
    const { device } = harness;
    const attached = await device.attach(
      HELD.id,
      fileOf("lease.png", Buffer.from([0x89, 0x50, 0x4e, 0x47, 1])),
      { title: "Lease, scanned", type: "core.file", tier: "feed" },
    );
    expect(attached.ok).toBe(true);
    if (!attached.ok) return;
    const file = await device.get(attached.value.item.item_id ?? "");
    expect(file.ok).toBe(true);
    if (!file.ok) return;
    expect(
      [file.value.type, file.value.properties.title, file.value.tier],
      "an attachment dropped the title, type or tier it was given",
    ).toEqual(["core.file", "Lease, scanned", "feed"]);
    // The witness: with nothing given, the same file would be an image
    // named for itself, so each value above is the one asked for.
    expect(file.value.properties.mime_type).toBe("image/png");
  });

  it("attaches only to an item the copy holds outside the bin", async () => {
    harness = await hydratedHarness("upload-attach-target", {
      items: held(),
    });
    const { device } = harness;
    const file = fileOf("note.txt", "attached\n");
    const absent = await device.attach("no-such-item", file);
    expect(
      absent.ok,
      "a file was attached to an item the copy does not hold",
    ).toBe(false);
    if (!absent.ok) expect(absent.refusal.code).toBe("not_found");
    // The witness: the same file attaches to the held item.
    expect((await device.attach(HELD.id, file)).ok).toBe(true);
    expect((await device.deleteItem(HELD.id)).ok).toBe(true);
    const binned = await device.attach(HELD.id, file);
    expect(
      binned.ok,
      "a file was attached to an item in the bin, which reads as absent",
    ).toBe(false);
    if (!binned.ok) expect(binned.refusal.code).toBe("not_found");
    expect(
      (await queueOf(device)).map((row) => row.kind),
      "a refused attachment queued something",
    ).toEqual(["upload_blob", "create_item", "create_edge", "delete_item"]);
  });

  it("counts an upload whose answer names other bytes", async () => {
    harness = await hydratedHarness("upload-misnamed", { items: held() });
    const { device } = harness;
    const bytes = Buffer.from("named one way\n");
    expect((await device.putBlob(fileOf("note.txt", bytes))).ok).toBe(true);

    harness.server.answer(
      "POST",
      "/blobs",
      uploaded(`sha256:${"b".repeat(64)}`),
      // A success that names nothing at all is no more readable.
      (request) => ({
        kind: "json",
        status: 201,
        body: {
          mime_type: request.headers["content-type"] ?? "",
          size_bytes: request.raw.length,
        },
      }),
      uploaded(),
    );
    const drained = await device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts[0]?.verdict,
      "an upload answered under another name was accepted, so a file item naming the queued bytes would name nothing the server holds",
    ).toBeNull();
    expect(drained.value.verdicts[0]?.refusals).toBe(1);
    const unnamed = await device.drain();
    expect(unnamed.ok).toBe(true);
    if (!unnamed.ok) return;
    expect(
      unnamed.value.verdicts[0]?.verdict,
      "an upload answered with no name was accepted",
    ).toBeNull();
    expect(unnamed.value.verdicts[0]?.refusals).toBe(2);

    // The witness: the same upload, answered under its own name, is
    // accepted, so the counts above are the name and not the door.
    const again = await device.drain();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(again.value.verdicts[0]?.verdict).toBe("accepted");
  });
});

describe("an edit behind an edit of the same item", () => {
  /** A second item the copy holds, for a fixture that needs one nobody else touches. */
  const QUIET = { id: "01a00000-0000-7000-8000-00000000000b", version: 7 };
  /** An item held under a natural key, for a create that lands on it. */
  const KEYED = {
    id: "01a00000-0000-7000-8000-00000000000c",
    version: 3,
    sourceId: "keyed.md",
  };
  const EDGE = "01a00000-0000-7000-8000-0000000000e1";

  /** The three items as the hydration serves them, the edge on the first. */
  function rows(): Record<
    string,
    Array<{ item: Parameters<typeof wireItem>[0] }>
  > {
    const properties = { title: "held", body: "held" };
    return {
      "core.note": [
        {
          item: {
            id: HELD.id,
            version: HELD.version,
            properties,
            edges: {
              references: {
                data: [edgeRow(EDGE, HELD.id, QUIET.id, 1, { weight: 1 })],
                next_cursor: null,
              },
            },
          },
        },
        { item: { id: QUIET.id, version: QUIET.version, properties } },
        {
          item: {
            id: KEYED.id,
            version: KEYED.version,
            properties,
            source_id: KEYED.sourceId,
          },
        },
      ],
    };
  }

  /** The item doors deciding as the server does, holding what `rows` serves. */
  function newDoor(linkField: string | null = null): FolderDoor {
    return new FolderDoor(
      [HELD, QUIET, KEYED].map(({ id, version }) => [
        id,
        {
          properties: { title: "held", body: "held" },
          source: SERVED_SOURCE,
          source_id: id === KEYED.id ? KEYED.sourceId : null,
          type: "core.note",
          version,
        },
      ]),
      undefined,
      undefined,
      undefined,
      linkField,
    );
  }

  /**
   * The item doors, deciding as the server does (`FolderDoor`, which
   * `fidelity.test.ts` holds to the server's decisions): an edit on the
   * version an item is at lands, one on a version it has left is merged against
   * that version, and a collision on a keep-both property writes a conflicted
   * copy.
   *
   * `refuse` answers an edit in the door's place where it answers anything,
   * given the edit's place among the edits of its item. `between` runs after
   * each edit the door answers and before the next is sent, which is where a
   * fixture has another device write.
   */
  function scriptDoor(
    harnessUnderTest: Harness,
    options: {
      refuse?: (
        id: string,
        nth: number,
        door: FolderDoor,
      ) => Answer | undefined;
      between?: (door: FolderDoor, id: string, nth: number) => void;
      /** The field the items' type names as its `link_field`. */
      linkField?: string;
    } = {},
  ): FolderDoor {
    const door = newDoor(options.linkField ?? null);
    const edits = new Map<string, number>();
    scriptWrites(harnessUnderTest.server, {
      create: [
        (request) => door.create(JSON.parse(request.body) as DoorCreate).answer,
      ],
      update: [
        (request) => {
          const id = request.pathname.split("/").at(-1) ?? "";
          const nth = (edits.get(id) ?? 0) + 1;
          edits.set(id, nth);
          const refused = options.refuse?.(id, nth, door);
          if (refused !== undefined) return refused;
          const answer = door.update(
            id,
            JSON.parse(request.body) as {
              properties?: Record<string, unknown>;
              version: number;
            },
            { resolve: request.query.get("conflict") === "auto" },
          );
          options.between?.(door, id, nth);
          return answer;
        },
      ],
      // Each settled write is reconciled against a fresh current item.
      read: [(request) => door.read(request.pathname.split("/").at(-1) ?? "")],
    });
    return door;
  }

  /**
   * The edge door as the server keeps it: an edit on the version the edge is
   * at is merged into its properties and moves it on, and one on any other is
   * refused naming the edge as it stands (`edges/update-stale-answer`).
   */
  function scriptEdgeDoor(harnessUnderTest: Harness): {
    version: number;
    properties: Record<string, unknown>;
  } {
    const edge = {
      version: 1,
      properties: { weight: 1 } as Record<string, unknown>,
    };
    harnessUnderTest.server.answer("PATCH", /^\/edges\/[^/]+$/, (request) => {
      const sent = JSON.parse(request.body) as {
        properties: Record<string, unknown>;
        version: number;
      };
      if (sent.version !== edge.version) {
        return answers.edgeVersionConflict(
          edgeRow(EDGE, HELD.id, QUIET.id, edge.version, edge.properties),
        );
      }
      edge.version += 1;
      edge.properties = { ...edge.properties, ...sent.properties };
      return writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: edge.version,
          properties: edge.properties,
        },
        200,
      );
    });
    harnessUnderTest.server.copyAnswer("GET", `/edges/${EDGE}`, () =>
      writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: edge.version,
          properties: edge.properties,
        },
        200,
      ),
    );
    return edge;
  }

  /** Another device's edit of an item the door holds, on the version it is at. */
  function elsewhere(
    door: FolderDoor,
    id: string,
    properties: Record<string, unknown>,
  ): void {
    const row = door.rows.get(id);
    if (row === undefined) {
      throw new Error(`the door holds no ${id} for another device to edit`);
    }
    door.update(id, { properties, version: row.version });
  }

  /** The versions the edits sent to `path` went out on, in the order they went. */
  function sentOn(harnessUnderTest: Harness, path: string): unknown[] {
    return harnessUnderTest.server.requests
      .filter(
        (request) => request.method === "PATCH" && request.pathname === path,
      )
      .map(
        (request) =>
          (JSON.parse(request.body) as { version?: unknown }).version,
      );
  }

  /** What a drain reported for the edits of one item or edge, in order. */
  function verdictsOf(
    report: DrainReport,
    kind: string,
    itemId: string,
  ): Array<string | null> {
    return report.verdicts
      .filter((entry) => entry.kind === kind && entry.item_id === itemId)
      .map((entry) => entry.verdict);
  }

  /** The body each conflicted copy the door holds carries. */
  function copies(door: FolderDoor): unknown[] {
    return door.conflictedCopies().map(([, row]) => row.properties.body);
  }

  async function edit(
    device: DeviceUnderTest,
    id: string,
    properties: Record<string, unknown>,
    version: number,
  ): Promise<void> {
    const queued = await device.update(id, { properties, version });
    expect(
      queued.ok,
      `the device would not queue an edit of ${id} on version ${String(version)}: ${JSON.stringify(queued)}`,
    ).toBe(true);
  }

  async function editEdge(
    device: DeviceUnderTest,
    properties: Record<string, unknown>,
    version: number,
  ): Promise<void> {
    const queued = await device.updateEdge(EDGE, { properties, version });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
  }

  async function drained(device: DeviceUnderTest): Promise<DrainReport> {
    const report = await device.drain();
    expect(report.ok, JSON.stringify(report)).toBe(true);
    if (!report.ok) throw new Error("unreachable: the assertion above threw");
    return report.value;
  }

  it("sends a second edit of an item on the version the first was answered with", async () => {
    harness = await hydratedHarness("edit-behind-edit", { items: rows() });
    const { device } = harness;
    // Both made before any drain, so both are based on the version the copy
    // holds: an edit waiting in the queue does not move it.
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const door = scriptDoor(harness);
    const report = await drained(device);

    expect(
      verdictsOf(report, "update_item", HELD.id),
      "the second edit was not taken as sent: the server merged it against the device's own first edit as though another device had written it",
    ).toEqual(["accepted", "accepted"]);
    // The witness: the same two edits, the second on the version both were
    // queued against, make this door keep the first on the item and write the
    // second to a conflicted copy.
    const control = newDoor();
    control.update(HELD.id, {
      properties: { body: "first" },
      version: HELD.version,
    });
    control.update(
      HELD.id,
      { properties: { body: "second" }, version: HELD.version },
      { resolve: true },
    );
    expect(copies(control)).toEqual(["second"]);
    expect(
      copies(door),
      "the server set the device's second edit aside in a conflicted copy, with its first edit left on the item",
    ).toEqual([]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit went out on the version both were queued against rather than the one the first came back with",
    ).toEqual([HELD.version, HELD.version + 1]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
    const read = await device.get(HELD.id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect([read.value.version, read.value.properties.body]).toEqual([
      HELD.version + 2,
      "second",
    ]);
  });

  it("rebases a chain of three edits one answer at a time", async () => {
    harness = await hydratedHarness("edit-chain", { items: rows() });
    const { device } = harness;
    for (const body of ["first", "second", "third"]) {
      await edit(device, HELD.id, { body }, HELD.version);
    }
    const door = scriptDoor(harness);
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "an edit in the chain went out on a version other than the answer to the edit ahead of it",
    ).toEqual([HELD.version, HELD.version + 1, HELD.version + 2]);
    expect(
      verdictsOf(report, "update_item", HELD.id),
      "an edit in the chain was merged against the device's own edit ahead of it",
    ).toEqual(["accepted", "accepted", "accepted"]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("third");
  });

  it("rebases the edits of its own unanswered create onto each answer in turn", async () => {
    harness = await hydratedHarness("edit-chain-own-create", {
      items: rows(),
    });
    const { device } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    expect(note.ok).toBe(true);
    if (!note.ok) return;
    const id = note.value.item_id ?? "a";
    // Based on the placeholder the copy holds for an unanswered create.
    await edit(device, id, { body: "first" }, 0);
    await edit(device, id, { body: "second" }, 0);
    const door = scriptDoor(harness);
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${id}`),
      "the first edit did not go out on the create's answer, or the second not on the first's",
    ).toEqual([1, 2]);
    expect(verdictsOf(report, "update_item", id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(door.rows.get(id)?.properties.body).toBe("second");
  });

  it("sends a second edit of an edge on the version the first was answered with", async () => {
    harness = await hydratedHarness("edge-edit-behind-edit", { items: rows() });
    const { device } = harness;
    await editEdge(device, { weight: 2 }, 1);
    await editEdge(device, { weight: 3 }, 1);
    scriptEdgeDoor(harness);
    const report = await drained(device);

    expect(
      verdictsOf(report, "update_edge", HELD.id),
      "the second edit of the edge was blocked as stale, having gone out on the version the first had already moved the edge past",
    ).toEqual(["accepted", "accepted"]);
    expect(sentOn(harness, `/edges/${EDGE}`)).toEqual([1, 2]);
    const edges = await device.edgesFrom(HELD.id);
    expect(edges.ok).toBe(true);
    const stored = edges.ok
      ? edges.value.find((row) => row.id === EDGE)
      : undefined;
    expect([stored?.version, stored?.properties.weight]).toEqual([3, 3]);
  });

  it("holds an edit behind one that went out unanswered, and sends it on that answer", async () => {
    harness = await hydratedHarness("edit-behind-unanswered", {
      items: rows(),
    });
    const { device } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    await editEdge(device, { weight: 2 }, 1);
    await editEdge(device, { weight: 3 }, 1);

    // The item's first edit goes out and its connection dies, so it has no
    // answer, and the pass ends there, leaving the edge's first edit waiting
    // unsent. An unreachable server would see none go out: the drain cannot
    // confirm its instance.
    const door = scriptDoor(harness, {
      refuse: (_id, nth) => (nth === 1 ? { kind: "drop" } : undefined),
    });
    scriptEdgeDoor(harness);
    expect((await device.drain()).ok).toBe(true);
    const waiting = (await queueOf(device)).filter(
      (row) => row.kind === "update_item" || row.kind === "update_edge",
    );
    expect(
      waiting.map((row) => [row.kind, row.verdict, row.reason]),
      "the edit behind one that went out unanswered was not held for that answer",
    ).toEqual([
      ["update_item", null, null],
      ["update_item", "blocked", "awaiting_dependency"],
      ["update_edge", null, null],
      ["update_edge", "blocked", "awaiting_dependency"],
    ]);

    const report = await drained(device);
    expect(
      sentOn(harness, `/items/${HELD.id}`).slice(1),
      "the second edit went out on the version both were queued against: it had gone out, unanswered, beside the first, and a body sent under its key cannot be moved",
    ).toEqual([HELD.version, HELD.version + 1]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
    expect(sentOn(harness, `/edges/${EDGE}`)).toEqual([1, 2]);
    expect(verdictsOf(report, "update_edge", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
  });

  it("holds an edit behind one the server failed to answer, even one queued while that was blocked", async () => {
    harness = await hydratedHarness("edit-behind-failure", { items: rows() });
    const { device, server } = harness;
    // The first drain meets a refused credential, which blocks the whole
    // queue. The next fails the first edit of the item, which ends the pass
    // before the edge's goes out (`queue-and-verdicts/environmental-ends-pass`), and the one
    // after takes whatever it is sent, as the server decides.
    const door = newDoor();
    let itemEdits = 0;
    server.answer(
      "PATCH",
      /^\/items\/[^/]+$/,
      answers.unauthorized(),
      (request) => {
        itemEdits += 1;
        if (itemEdits === 1) return answers.serverFault();
        return door.update(
          HELD.id,
          JSON.parse(request.body) as {
            properties?: Record<string, unknown>;
            version: number;
          },
          { resolve: true },
        );
      },
    );
    server.copyAnswer("GET", `/items/${HELD.id}`, () => door.read(HELD.id));
    const edge = {
      version: 1,
      properties: { weight: 1 } as Record<string, unknown>,
    };
    server.copyAnswer("GET", `/edges/${EDGE}`, () =>
      writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: edge.version,
          properties: edge.properties,
        },
        200,
      ),
    );
    server.answer("PATCH", /^\/edges\/[^/]+$/, (request) => {
      const sent = JSON.parse(request.body) as {
        properties: Record<string, unknown>;
        version: number;
      };
      if (sent.version !== edge.version) {
        return answers.edgeVersionConflict(
          edgeRow(EDGE, HELD.id, QUIET.id, edge.version, edge.properties),
        );
      }
      edge.version += 1;
      edge.properties = { ...edge.properties, ...sent.properties };
      return writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: edge.version,
          properties: edge.properties,
        },
        200,
      );
    });

    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await editEdge(device, { weight: 2 }, 1);
    expect((await device.drain()).ok).toBe(true);
    // Queued behind blocked edits, so neither waits on the one ahead
    // through a dependency.
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    await editEdge(device, { weight: 3 }, 1);
    expect((await device.drain()).ok).toBe(true);
    const waiting = (await queueOf(device)).filter(
      (row) => row.kind === "update_item" || row.kind === "update_edge",
    );
    expect(
      waiting.map((row) => [row.kind, row.verdict, row.reason]),
      "an edit went out beside the edit ahead of it, which the server had failed to answer, rather than waiting for that answer",
    ).toEqual([
      ["update_item", null, null],
      ["update_edge", null, null],
      ["update_item", "blocked", "awaiting_dependency"],
      ["update_edge", "blocked", "awaiting_dependency"],
    ]);

    const report = await drained(device);
    expect(sentOn(harness, `/items/${HELD.id}`)).toEqual([
      HELD.version,
      HELD.version,
      HELD.version,
      HELD.version + 1,
    ]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
    expect(sentOn(harness, `/edges/${EDGE}`)).toEqual([1, 2]);
    expect(verdictsOf(report, "update_edge", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(edge.properties.weight).toBe(3);
  });

  it("sends an edge edit behind a blocked or refused one as it stands", async () => {
    const other = "01a00000-0000-7000-8000-0000000000e2";
    const served = [
      edgeRow(EDGE, HELD.id, QUIET.id, 1, { weight: 1 }),
      edgeRow(other, HELD.id, KEYED.id, 1, { weight: 1 }),
    ];
    harness = await hydratedHarness("edge-edit-behind-refusal", {
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              edges: { references: { data: served, next_cursor: null } },
            },
          },
          { item: { id: QUIET.id, version: QUIET.version } },
          { item: { id: KEYED.id, version: KEYED.version } },
        ],
      },
    });
    const { device, server } = harness;
    for (const id of [EDGE, other]) {
      for (const weight of [2, 3]) {
        const queued = await device.updateEdge(id, {
          properties: { weight },
          version: 1,
        });
        expect(queued.ok, JSON.stringify(queued)).toBe(true);
      }
    }
    // One edge has moved on elsewhere, so every edit of it on 1 is refused
    // as stale and blocked. The first edit of the other is refused outright,
    // and the second meets a busy server. A refusal is reconciled against
    // the edges the server holds.
    server.copyAnswer("GET", `/edges/${other}`, {
      kind: "json",
      status: 200,
      body: { edge: served.find((row) => row.id === other) },
    });
    let otherEdits = 0;
    server.answer("PATCH", /^\/edges\/[^/]+$/, (request) => {
      if (request.pathname === `/edges/${EDGE}`) {
        return answers.edgeVersionConflict(
          edgeRow(EDGE, HELD.id, QUIET.id, 2, { weight: 5 }),
        );
      }
      otherEdits += 1;
      return otherEdits === 1
        ? refusal(400, "validation_error", "not an edit this takes")
        : answers.serverFault();
    });
    server.copyAnswer("GET", `/items/${HELD.id}/edges`, {
      kind: "json",
      status: 200,
      body: { data: served, next_cursor: null },
    });
    expect((await device.drain()).ok).toBe(true);

    const edits = (await queueOf(device)).filter(
      (row) => row.kind === "update_edge",
    );
    expect(
      edits.map((row) => [row.edge_id, row.verdict, row.reason]),
      "an edge edit behind a blocked or refused one was held or refused with it, rather than sent as it stands",
    ).toEqual([
      [EDGE, "blocked", "conflict_unresolved"],
      [EDGE, "blocked", "conflict_unresolved"],
      [other, "refused", "validation_error"],
      [other, null, null],
    ]);
    // The queue names the write ahead of each second edit, so the two
    // going out is the rule and not edits the queue never ordered.
    expect(edits.map((row) => row.follows)).toEqual([
      null,
      edits[0]?.id,
      null,
      edits[2]?.id,
    ]);
    expect([
      sentOn(harness, `/edges/${EDGE}`),
      sentOn(harness, `/edges/${other}`),
    ]).toEqual([
      [1, 1],
      [1, 1],
    ]);
    // The refused edit was reconciled away and the one still waiting behind
    // it laid back over what the server holds.
    const held = await device.edgesFrom(HELD.id);
    expect(held.ok).toBe(true);
    expect(
      held.ok
        ? held.value.find((edge) => edge.id === other)?.properties.weight
        : undefined,
      "the reconcile of the refused edge edit erased the edit still waiting behind it",
    ).toBe(3);
  });

  it("sends an edge edit queued behind two blocked ones, which hold nothing", async () => {
    harness = await startHarness("edge-edit-behind-blocked");
    const { device, server } = harness;
    const edge = edgeRow(EDGE, HELD.id, QUIET.id, 1, { weight: 1 });
    scriptHydration(server, {
      head: "10",
      items: {
        "core.note": [
          {
            item: {
              id: HELD.id,
              version: HELD.version,
              edges: { references: { data: [edge], next_cursor: null } },
            },
          },
          { item: { id: QUIET.id, version: QUIET.version } },
        ],
      },
    });
    // Another device's edit of the edge, which the copy takes in once its
    // own two edits are blocked.
    const moved = { ...edge, version: 2, properties: { weight: 5 } };
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [edgeEvent("11", "edge.updated", moved)]),
    );
    // The edge door as the server keeps it: an edit on the version the edge
    // is at is taken, and one on any other is refused naming the edge.
    const held = { version: 2, properties: { weight: 5 } };
    server.copyAnswer("GET", `/edges/${EDGE}`, () =>
      writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: held.version,
          properties: held.properties,
        },
        200,
      ),
    );
    server.answer("PATCH", /^\/edges\/[^/]+$/, (request) => {
      const sent = JSON.parse(request.body) as {
        properties: Record<string, unknown>;
        version: number;
      };
      if (sent.version !== held.version) {
        return answers.edgeVersionConflict(
          edgeRow(EDGE, HELD.id, QUIET.id, held.version, held.properties),
        );
      }
      held.version += 1;
      held.properties = { ...held.properties, ...sent.properties };
      return writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: held.version,
          properties: held.properties,
        },
        200,
      );
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await editEdge(device, { weight: 2 }, 1);
    await editEdge(device, { weight: 3 }, 1);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    await editEdge(device, { weight: 4 }, 2);
    const report = await drained(device);

    const edits = (await queueOf(device)).filter(
      (row) => row.kind === "update_edge",
    );
    expect(
      edits.map((row) => [row.verdict, row.reason]),
      "an edge edit queued behind two the server blocked was held behind them, and nothing it waits for can ever answer",
    ).toEqual([
      ["blocked", "conflict_unresolved"],
      ["blocked", "conflict_unresolved"],
      ["accepted", null],
    ]);
    expect(verdictsOf(report, "update_edge", HELD.id)).toEqual(["accepted"]);
    expect(sentOn(harness, `/edges/${EDGE}`)).toEqual([1, 1, 2]);
    expect(held.properties.weight).toBe(4);
  });

  it("sends a delete of an item only once the edits of it ahead are answered", async () => {
    harness = await hydratedHarness("delete-behind-edits", { items: rows() });
    const { device, server } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const deleted = await device.deleteItem(HELD.id);
    expect(deleted.ok, JSON.stringify(deleted)).toBe(true);
    // The first drain fails the first edit; the next takes everything, and
    // a delete puts the item in the bin, where an edit finds nothing.
    const door = scriptDoor(harness, {
      refuse: (_id, nth) => (nth === 1 ? answers.serverFault() : undefined),
    });
    server.answer("DELETE", /^\/items\/[^/]+$/, (request) => {
      door.trash(request.pathname.split("/").at(-1) ?? "");
      return writeAnswers.ok();
    });
    expect((await device.drain()).ok).toBe(true);

    const writes = (await queueOf(device)).filter(
      (row) => row.item_id === HELD.id,
    );
    expect(
      writes.map((row) => [row.kind, row.verdict, row.reason]),
      "the delete went out while an edit of the item ahead of it had no answer, which puts the item in the bin before the edit reaches it",
    ).toEqual([
      ["update_item", null, null],
      ["update_item", "blocked", "awaiting_dependency"],
      ["delete_item", "blocked", "awaiting_dependency"],
    ]);
    // What holds each: the write ahead of it to the item, which the queue
    // names.
    expect(writes.map((row) => [row.depends_on, row.follows])).toEqual([
      [[], null],
      [[], writes[0]?.id],
      [[], writes[1]?.id],
    ]);

    const report = await drained(device);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(verdictsOf(report, "delete_item", HELD.id)).toEqual(["accepted"]);
    expect(
      server.requests
        .filter(
          (request) =>
            request.pathname === `/items/${HELD.id}` &&
            request.method !== "GET",
        )
        .map((request) => request.method),
    ).toEqual(["PATCH", "PATCH", "PATCH", "DELETE"]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
  });

  it("holds an edit behind one the server answered unreadably, and sends it as it stands once that one is dead", async () => {
    harness = await hydratedHarness("edit-behind-dead", { items: rows() });
    const { device, server } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    await editEdge(device, { weight: 2 }, 1);
    await editEdge(device, { weight: 3 }, 1);
    // A success whose body names no item: an answer the device cannot read,
    // counted each time, until the ceiling makes the first edits dead.
    const unreadable: Answer = {
      kind: "json",
      status: 200,
      body: { nothing: "a device can read" },
    };
    // The witness: two edits of an item the server answers.
    await edit(device, QUIET.id, { body: "first" }, QUIET.version);
    await edit(device, QUIET.id, { body: "second" }, QUIET.version);
    const door = scriptDoor(harness, {
      refuse: (id, nth) =>
        id === HELD.id && nth <= 5 ? unreadable : undefined,
    });
    server.answer("PATCH", /^\/edges\/[^/]+$/, unreadable);
    server.copyAnswer("GET", `/items/${HELD.id}/edges`, {
      kind: "json",
      status: 200,
      body: {
        data: [edgeRow(EDGE, HELD.id, QUIET.id, 1, { weight: 1 })],
        next_cursor: null,
      },
    });
    for (let pass = 1; pass <= 4; pass += 1) {
      expect((await device.drain()).ok).toBe(true);
      const edits = (await queueOf(device)).filter(
        (row) => row.kind === "update_item" && row.item_id === HELD.id,
      );
      expect(
        edits.map((row) => [row.verdict, row.reason, row.refusals]),
        `on drain ${String(pass)} the second edit did not wait for an answer to the first, which the device could not read`,
      ).toEqual([
        [null, null, pass],
        ["blocked", "awaiting_dependency", 0],
      ]);
    }
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${QUIET.id}`),
      "the edit behind an accepted one did not move onto its answer, so nothing below is about which answers it moves onto",
    ).toEqual([QUIET.version, QUIET.version + 1]);
    expect(
      verdictsOf(report, "update_item", HELD.id),
      "the first edit did not die at the ceiling, or the second did not go once it had",
    ).toEqual(["dead", "accepted"]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the edit behind a dead one moved off its own base, onto a version nothing this device read says the item reached",
    ).toEqual([3, 3, 3, 3, 3, 3]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
    // And an edge's: behind a dead edit it goes as it stands, and meets the
    // same unreadable answer.
    const edges = (await queueOf(device)).filter(
      (row) => row.kind === "update_edge",
    );
    expect(
      edges.map((row) => [row.verdict, row.refusals]),
      "the edge edit behind a dead one was not sent as it stands",
    ).toEqual([
      ["dead", 5],
      [null, 1],
    ]);
    expect(sentOn(harness, `/edges/${EDGE}`)).toEqual([1, 1, 1, 1, 1, 1]);
  });

  it("sends the edit behind a conflicted one on its own base, not the version the conflict came back with", async () => {
    harness = await hydratedHarness("edit-behind-conflict", { items: rows() });
    const { device } = harness;
    await edit(device, HELD.id, { title: "one" }, HELD.version);
    await edit(device, HELD.id, { body: "two" }, HELD.version);
    // The title keeps it an edit of the item rather than of the copy the
    // second one makes.
    await edit(
      device,
      HELD.id,
      { title: "three", body: "three" },
      HELD.version,
    );
    // Once the first edit lands, another device changes the body, so the
    // second comes back conflicted.
    const door = scriptDoor(harness, {
      between: (scripted, id, nth) => {
        if (nth === 1) elsewhere(scripted, id, { body: "elsewhere" });
      },
    });
    const report = await drained(device);
    const sent = sentOn(harness, `/items/${HELD.id}`);

    expect(
      verdictsOf(report, "update_item", HELD.id),
      "the edits did not come back as the fixture arranged, so nothing below is about what follows a conflict",
    ).toEqual(["accepted", "conflicted", "conflicted"]);
    // The witness: behind the accepted edit, the next one moved.
    expect(
      sent[1],
      "the edit behind an accepted one did not move onto its answer, so the next assertion says nothing about a conflict",
    ).toBe(HELD.version + 1);
    // The third was made against the second's body, which the answer to the
    // first does not hold, so it stayed on the version it read.
    expect(
      sent[2],
      "the edit behind a conflicted one moved onto a version holding a body it never read, where the server takes it over the other device's body as though this device had read it",
    ).toBe(HELD.version);
    expect(
      door.rows.get(HELD.id)?.properties.body,
      "the other device's body was overwritten by an edit that never read it",
    ).toBe("elsewhere");
    expect(copies(door)).toEqual(["two", "three"]);
  });

  it("sends the edit behind a refused or blocked one on its own base", async () => {
    harness = await hydratedHarness("edit-behind-refusal", { items: rows() });
    const { device } = harness;
    for (const id of [HELD.id, QUIET.id]) {
      const version = id === HELD.id ? HELD.version : QUIET.version;
      await edit(device, id, { title: "one" }, version);
      await edit(device, id, { title: "two" }, version);
      await edit(device, id, { body: "three" }, version);
    }
    // After each item's first edit lands, another device changes its body.
    // The second edit of the first item is then refused as naming a version
    // no snapshot covers, naming the item as it now stands, and the second
    // edit of the other item is refused outright.
    const door = scriptDoor(harness, {
      between: (scripted, id, nth) => {
        if (nth === 1) elsewhere(scripted, id, { body: "elsewhere" });
      },
      refuse: (id, nth, scripted) => {
        if (nth !== 2) return undefined;
        if (id === QUIET.id) {
          return refusal(400, "validation_error", "not an edit this takes");
        }
        const row = scripted.rows.get(id);
        return answers.ancestorUnavailable(
          {
            id,
            version: row?.version ?? 0,
            properties: row?.properties ?? {},
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: null,
            type: "core.note",
          },
          HELD.version + 1,
        );
      },
    });
    const report = await drained(device);

    expect(
      [
        verdictsOf(report, "update_item", HELD.id),
        verdictsOf(report, "update_item", QUIET.id),
      ],
      "the edits did not come back as the fixture arranged, so nothing below is about what follows a refusal",
    ).toEqual([
      ["accepted", "blocked", "conflicted"],
      ["accepted", "refused", "conflicted"],
    ]);
    // The witness: behind each accepted edit, the next one moved.
    expect(
      [
        sentOn(harness, `/items/${HELD.id}`)[1],
        sentOn(harness, `/items/${QUIET.id}`)[1],
      ],
      "the edit behind an accepted one did not move onto its answer, so the next assertion says nothing about a refusal",
    ).toEqual([HELD.version + 1, QUIET.version + 1]);
    expect(
      [
        sentOn(harness, `/items/${HELD.id}`)[2],
        sentOn(harness, `/items/${QUIET.id}`)[2],
      ],
      "the edit behind a blocked or refused one moved onto a version the item reached without it, where the server takes it over the other device's body",
    ).toEqual([HELD.version + 1, QUIET.version + 1]);
    expect(
      [
        door.rows.get(HELD.id)?.properties.body,
        door.rows.get(QUIET.id)?.properties.body,
      ],
      "the other device's body was overwritten by an edit that never read it",
    ).toEqual(["elsewhere", "elsewhere"]);
  });

  it("leaves a change another device makes between two edits for the server to merge or conflict", async () => {
    harness = await hydratedHarness("edit-between-sends", { items: rows() });
    const { device } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const door = scriptDoor(harness, {
      between: (scripted, id, nth) => {
        if (nth === 1) elsewhere(scripted, id, { body: "elsewhere" });
      },
    });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit went out on some version other than the one the first came back with: on the version both were queued against it collides with the device's own first edit, and on the server's newest it is taken over the other device's body without a word",
    ).toEqual([HELD.version, HELD.version + 1]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "conflicted",
    ]);
    expect(
      door.rows.get(HELD.id)?.properties.body,
      "the other device's body did not survive on the item",
    ).toBe("elsewhere");
    expect(copies(door)).toEqual(["second"]);
  });

  it("sends an edit on its own base where the edit ahead of it was applied over another device's write", async () => {
    harness = await hydratedHarness("edit-behind-merge", { items: rows() });
    const { device } = harness;
    await edit(device, HELD.id, { title: "mine" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    // The control: two edits of an item nobody else writes.
    await edit(device, QUIET.id, { body: "first" }, QUIET.version);
    await edit(device, QUIET.id, { body: "second" }, QUIET.version);
    const door = scriptDoor(harness);
    // Before anything is sent, another device changes the body of the first
    // item, which this copy never reads. The device's first edit changes the
    // title alone, so the server merges it over that change and answers it
    // accepted, a version past the one after its base.
    elsewhere(door, HELD.id, { body: "elsewhere" });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${QUIET.id}`),
      "the edit behind an accepted one did not move onto its answer, so nothing below is about which answers it moves onto",
    ).toEqual([QUIET.version, QUIET.version + 1]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the edit behind one the server merged over another device's write moved onto that answer, which holds a body this device never read, so the server took the edit over it as though it had",
    ).toEqual([HELD.version, HELD.version]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "conflicted",
    ]);
    expect(
      door.rows.get(HELD.id)?.properties,
      "the other device's body was overwritten, or the device's own title was lost",
    ).toEqual({ title: "mine", body: "elsewhere" });
    expect(copies(door)).toEqual(["second"]);
  });

  it("sends an edit on the answer to one merged over another device's write where that write left what it carries alone", async () => {
    harness = await hydratedHarness("edit-behind-merge-apart", {
      items: rows(),
    });
    const { device } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const door = scriptDoor(harness);
    // Before anything is sent, another device changes the title, which
    // neither edit carries. The first edit is merged over it and answered
    // accepted, a version past the one after its base.
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const report = await drained(device);

    // The witness: sent on the version both were queued against, the
    // second edit collides with the first, which changed the body since.
    const control = newDoor();
    elsewhere(control, HELD.id, { title: "elsewhere" });
    control.update(HELD.id, {
      properties: { body: "first" },
      version: HELD.version,
    });
    control.update(
      HELD.id,
      { properties: { body: "second" }, version: HELD.version },
      { resolve: true },
    );
    expect(copies(control)).toEqual(["second"]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit went out on the version both were queued against, where the server merges it against the device's own first edit, though the answer to that edit held the body the second was made against",
    ).toEqual([HELD.version, HELD.version + 2]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(copies(door)).toEqual([]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "elsewhere",
      body: "second",
    });
  });

  it("keeps the later item a catch-up brought over an older answer replayed after it", async () => {
    harness = await startHarness("replay-after-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    // The server took the edit at 4 and another device wrote 5; the device
    // hears of both from the stream while its own answer is still lost.
    const door = newDoor();
    door.update(HELD.id, { properties: { body: "first" }, version: 3 });
    const firstAnswer = answers.updated(door.wire(HELD.id));
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const { edges: _four, ...four } = wireItem({
      id: HELD.id,
      version: 4,
      properties: { title: "held", body: "first" },
    });
    const { edges: _five, ...five } = door.wire(HELD.id);
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("12", [
        copyItemEvent("11", "item.updated", four),
        copyItemEvent("12", "item.updated", five),
      ]),
    );
    // The first send is cut off; the second is answered from the server's
    // record, with the item as it was at 4; the edit behind it meets a busy
    // server once; the rest reach the door.
    server.copyAnswer("GET", `/items/${HELD.id}`, () => door.read(HELD.id));
    let sends = 0;
    server.answer("PATCH", /^\/items\/[^/]+$/, (request) => {
      sends += 1;
      if (sends === 1) return answers.dropped();
      if (sends === 2 && firstAnswer.kind === "json") {
        return {
          ...firstAnswer,
          headers: { "Idempotency-Replayed": "true" },
        };
      }
      if (sends === 3) return answers.serverFault();
      return door.update(
        HELD.id,
        JSON.parse(request.body) as {
          properties?: Record<string, unknown>;
          version: number;
        },
        { resolve: true },
      );
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { notes: "behind" }, HELD.version);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const replayed = await drained(device);
    // The witness: the answer that came was the replay, at 4.
    expect(
      replayed.verdicts.map((entry) => [entry.verdict, entry.replayed]),
    ).toEqual([
      ["accepted", true],
      [null, false],
    ]);

    const read = await device.get(HELD.id);
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect(
      [read.value.version, read.value.properties],
      "the copy took the replayed answer at 4 over the item at 5 the stream had brought, and lost the other device's title",
    ).toEqual([
      HELD.version + 2,
      { title: "elsewhere", body: "first", notes: "behind" },
    ]);
    // The edit behind the replayed one went out on its answer, 4, and lands
    // on the item the other device moved on.
    const behind = await drained(device);
    expect(verdictsOf(behind, "update_item", HELD.id)).toEqual(["accepted"]);
    expect(sentOn(harness, `/items/${HELD.id}`)).toEqual([
      HELD.version,
      HELD.version,
      HELD.version + 1,
      HELD.version + 1,
    ]);
    // An edit made now is based on the item the copy holds, and lands on it.
    await edit(device, HELD.id, { body: "third" }, HELD.version + 3);
    const report = await drained(device);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual(["accepted"]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "elsewhere",
      body: "third",
      notes: "behind",
    });
  });

  it("drops from a moved edit a property it carries at the value it read", async () => {
    harness = await hydratedHarness("edit-drops-unchanged", { items: rows() });
    const { device } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    // The second carries the title at the value it read, which is no change.
    await edit(
      device,
      HELD.id,
      { title: "held", body: "second" },
      HELD.version,
    );
    const door = scriptDoor(harness);
    // Before anything is sent, another device retitles the item, which the
    // first edit does not touch, so it is merged over that and answered a
    // version past the one after its base.
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit did not move onto the answer to the first, so nothing below is about what a move carries",
    ).toEqual([HELD.version, HELD.version + 2]);
    const second = harness.server.requests
      .filter(
        (request) =>
          request.method === "PATCH" &&
          request.pathname === `/items/${HELD.id}`,
      )
      .map(
        (request) =>
          (JSON.parse(request.body) as { properties: Record<string, unknown> })
            .properties,
      )[1];
    expect(
      second,
      "a moved edit still carried the title it read, which on the answer's version asserts it over the other device's retitle",
    ).toEqual({ body: "second" });
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "elsewhere",
      body: "second",
    });
  });

  it("sends an edit on the answer to one the server answered merged, where the collision left what it carries alone", async () => {
    harness = await hydratedHarness("edit-behind-merged", { items: rows() });
    const { device } = harness;
    await edit(device, HELD.id, { title: "mine" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const door = scriptDoor(harness);
    // Another device retitles the item first, so the device's own title
    // collides and the server resolves it by the last writer: an answer of
    // `merged`, not `accepted`, naming the title.
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const report = await drained(device);

    expect(
      verdictsOf(report, "update_item", HELD.id),
      "the first edit was not answered merged, so nothing here is about moving onto a merged answer",
    ).toEqual(["merged", "accepted"]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the edit behind a merged one did not move onto its answer, which holds the body it was made against, and went out on the version both were queued against",
    ).toEqual([HELD.version, HELD.version + 2]);
    expect(copies(door)).toEqual([]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "mine",
      body: "second",
    });
  });

  it("sends each of three edits on the answer ahead of it, the first merged over another device's write", async () => {
    harness = await hydratedHarness("edit-chain-behind-merge", {
      items: rows(),
    });
    const { device } = harness;
    for (const body of ["first", "second", "third"]) {
      await edit(device, HELD.id, { body }, HELD.version);
    }
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the third edit did not reach the second's answer, which holds the body it was made against, and went out on the version all three were queued against",
    ).toEqual([HELD.version, HELD.version + 2, HELD.version + 3]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
      "accepted",
    ]);
    // The witness: the three sent on the version they were queued against
    // leave the first on the item and set the other two aside in copies.
    const control = newDoor();
    elsewhere(control, HELD.id, { title: "elsewhere" });
    for (const body of ["first", "second", "third"]) {
      control.update(
        HELD.id,
        { properties: { body }, version: HELD.version },
        { resolve: true },
      );
    }
    expect(copies(control)).toEqual(["second", "third"]);
    expect(
      copies(door),
      "an edit of the chain was set aside in a conflicted copy, colliding with the device's own edit ahead of it",
    ).toEqual([]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "elsewhere",
      body: "third",
    });
  });

  it("orders the writes a create moves onto an item behind that item's own writes still waiting", async () => {
    harness = await hydratedHarness("landing-behind-waiting", {
      items: rows(),
    });
    const { device, server } = harness;
    // A create under the natural key of an item the copy holds, which lands on
    // the item, then an edit of that item, and an edit of the create.
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
      properties: { title: "created", body: "held" },
    });
    expect(keyed.ok, JSON.stringify(keyed)).toBe(true);
    if (!keyed.ok) return;
    await edit(device, KEYED.id, { body: "first" }, KEYED.version);
    await edit(device, keyed.value.item_id ?? "k", { body: "second" }, 0);
    // The edit of the item meets a busy server; the rest reach the door.
    server.answer("PATCH", /^\/items\/[^/]+$/, answers.serverFault());
    scriptDoor(harness);
    expect((await device.drain()).ok).toBe(true);

    const writes = (await queueOf(device)).filter(
      (row) => row.item_id === KEYED.id,
    );
    // The witness: the create landed on the item and took its edit with it.
    expect(writes.map((row) => [row.kind, row.verdict])).toEqual([
      ["create_item", "accepted"],
      ["update_item", null],
      ["update_item", "blocked"],
    ]);
    expect(
      [writes[2]?.reason, writes[2]?.follows],
      "the edit moved onto the item with the create went out beside the item's own edit, which had no answer",
    ).toEqual(["awaiting_dependency", writes[1]?.id]);
    expect(
      server.requests
        .filter((request) => request.method === "PATCH")
        .map((request) => request.pathname),
    ).toEqual([`/items/${KEYED.id}`]);
  });

  it("orders a create carrying the natural key of an item the copy holds behind that item's edit still waiting", async () => {
    harness = await hydratedHarness("keyed-create-behind-waiting", {
      items: rows(),
    });
    const { device, server } = harness;
    // An edit of the item the key names, then a create under that key, which
    // the server will land on the same item.
    await edit(device, KEYED.id, { body: "first" }, KEYED.version);
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
      properties: { title: "created" },
    });
    expect(keyed.ok, JSON.stringify(keyed)).toBe(true);
    if (!keyed.ok) return;
    // The first drain finds the server busy; the next reaches the door.
    const door = scriptDoor(harness, {
      refuse: (_id, nth) => (nth === 1 ? answers.serverFault() : undefined),
    });
    expect((await device.drain()).ok).toBe(true);

    const create = (await queueOf(device)).find(
      (row) => row.kind === "create_item",
    );
    const rowEdit = (await queueOf(device)).find(
      (row) => row.kind === "update_item",
    );
    expect(
      [create?.verdict, create?.reason, create?.follows],
      "the create went out beside the edit of the item it lands on, which had no answer",
    ).toEqual(["blocked", "awaiting_dependency", rowEdit?.id]);
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ),
    ).toEqual([]);

    // With the edit answered, the create goes after it, and lands on the
    // item the edit moved on.
    const report = await drained(device);
    expect(verdictsOf(report, "create_item", KEYED.id)).toEqual(["accepted"]);
    expect(
      server.requests
        .filter(
          (request) =>
            (request.method === "PATCH" &&
              request.pathname === `/items/${KEYED.id}`) ||
            (request.method === "POST" && request.pathname === "/items"),
        )
        .map((request) => request.method),
    ).toEqual(["PATCH", "PATCH", "POST"]);
    expect(door.rows.get(KEYED.id)?.properties).toEqual({
      title: "created",
      body: "first",
    });
  });

  it("holds an edit of an item behind a create carrying its natural key that had no answer", async () => {
    harness = await hydratedHarness("edit-behind-keyed-create", {
      items: rows(),
    });
    const { device, server } = harness;
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
      properties: { title: "created" },
    });
    expect(keyed.ok, JSON.stringify(keyed)).toBe(true);
    if (!keyed.ok) return;
    await edit(device, KEYED.id, { body: "first" }, KEYED.version);
    // The create meets a busy server; the edit would reach the door.
    server.answer("POST", "/items", answers.serverFault());
    scriptDoor(harness);
    expect((await device.drain()).ok).toBe(true);

    const queue = await queueOf(device);
    const rowEdit = queue.find((row) => row.kind === "update_item");
    // The witness: the create went out and had no answer.
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ),
      "the create went out other than once, so the edit is not waiting on the one answer it lacks",
    ).toHaveLength(1);
    expect(queue.find((row) => row.kind === "create_item")?.verdict).toBe(null);
    expect(
      [rowEdit?.verdict, rowEdit?.reason, rowEdit?.follows],
      "the edit of the item went out beside a create the server lands on that item, which had no answer",
    ).toEqual(["blocked", "awaiting_dependency", keyed.value.id]);
    expect(sentOn(harness, `/items/${KEYED.id}`)).toEqual([]);
  });

  it("orders a tag a refused create moves onto an item behind that item's own edit still waiting", async () => {
    harness = await hydratedHarness("landing-refused-behind-waiting", {
      items: rows(),
    });
    const { device, server } = harness;
    // A create under the natural key of an item the copy holds, claiming there
    // is no item, then an edit of that item, and a tag on the create.
    const created = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: 0,
      properties: { title: "mine", body: "mine" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    await edit(device, KEYED.id, { body: "first" }, KEYED.version);
    expect((await device.addTag(created.value.item_id ?? "", "kept")).ok).toBe(
      true,
    );
    // The item's edit meets a busy server, and the create is refused, its
    // envelope naming the item, which the device reads (39).
    scriptWrites(server, {
      update: [answers.serverFault()],
      read: [
        answers.updated(
          wireItem({
            id: KEYED.id,
            version: KEYED.version,
            source_id: KEYED.sourceId,
            properties: { title: "held", body: "held" },
          }),
        ),
      ],
      create: [
        answers.ancestorUnavailable(
          {
            id: KEYED.id,
            version: KEYED.version,
            properties: { title: "held", body: "held" },
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: KEYED.sourceId,
            type: "core.note",
          },
          0,
        ),
      ],
      tags: [writeAnswers.tags(["kept"])],
    });
    expect((await device.drain()).ok).toBe(true);

    const queue = await queueOf(device);
    const tag = queue.find((row) => row.kind === "add_tag");
    const rowEdit = queue.find(
      (row) => row.kind === "update_item" && row.item_id === KEYED.id,
    );
    // The witness: the create was refused onto the item and the tag, which
    // adds to it, moved there with it.
    expect([
      queue.find((row) => row.kind === "create_item")?.verdict,
      tag?.item_id,
    ]).toEqual(["refused", KEYED.id]);
    expect(
      [tag?.verdict, tag?.reason, tag?.follows],
      "the tag moved onto the item went out beside the item's own edit, which had no answer",
    ).toEqual(["blocked", "awaiting_dependency", rowEdit?.id]);
    const sent = (method: string, pathname: string | RegExp) =>
      server.requests.filter(
        (request) =>
          request.method === method &&
          (typeof pathname === "string"
            ? request.pathname === pathname
            : pathname.test(request.pathname)),
      ).length;
    // The create and the item's edit went out, the edit to meet the busy
    // server, and no tag went anywhere.
    expect(
      [sent("POST", "/items"), sent("PATCH", `/items/${KEYED.id}`)],
      "the create or the item's edit went out other than once, so the tag is not waiting on the one edit that had no answer",
    ).toEqual([1, 1]);
    expect(sent("POST", /^\/items\/[^/]+\/tags$/)).toBe(0);
  });

  it("keeps the later edge a catch-up brought over an older edge answer replayed after it", async () => {
    harness = await startHarness("edge-replay-after-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    // The server took the edit at 2 and another device wrote 3; the device
    // hears of both from the stream while its own answer is still lost.
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("12", [
        edgeEvent(
          "11",
          "edge.updated",
          edgeRow(EDGE, HELD.id, QUIET.id, 2, { weight: 2 }),
        ),
        edgeEvent(
          "12",
          "edge.updated",
          edgeRow(EDGE, HELD.id, QUIET.id, 3, { weight: 2, color: "red" }),
        ),
      ]),
    );
    const atTwo = writeAnswers.edge(
      {
        id: EDGE,
        from_id: HELD.id,
        to_id: QUIET.id,
        version: 2,
        properties: { weight: 2 },
      },
      200,
    );
    server.copyAnswer(
      "GET",
      `/edges/${EDGE}`,
      writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version: 3,
          properties: { weight: 2, color: "red" },
        },
        200,
      ),
    );
    let sends = 0;
    server.answer("PATCH", /^\/edges\/[^/]+$/, () => {
      sends += 1;
      if (sends === 1) return answers.dropped();
      return atTwo.kind === "json"
        ? { ...atTwo, headers: { "Idempotency-Replayed": "true" } }
        : atTwo;
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await editEdge(device, { weight: 2 }, 1);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const report = await drained(device);
    // The witness: the answer that came was the replay, at 2.
    expect(
      report.verdicts.map((entry) => [entry.verdict, entry.replayed]),
    ).toEqual([["accepted", true]]);

    const edges = await device.edgesFrom(HELD.id);
    expect(edges.ok).toBe(true);
    const stored = edges.ok
      ? edges.value.find((row) => row.id === EDGE)
      : undefined;
    expect(
      [stored?.version, stored?.properties],
      "the copy took the replayed edge answer at 2 over the edge at 3 the stream had brought",
    ).toEqual([3, { weight: 2, color: "red" }]);
  });

  it("keeps the later edge a catch-up brought where the read after an edge answer returns an older one", async () => {
    harness = await startHarness("edge-read-older-than-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("12", [
        edgeEvent(
          "11",
          "edge.updated",
          edgeRow(EDGE, HELD.id, QUIET.id, 2, { weight: 2 }),
        ),
        edgeEvent(
          "12",
          "edge.updated",
          edgeRow(EDGE, HELD.id, QUIET.id, 3, { weight: 2, color: "red" }),
        ),
      ]),
    );
    const atTwo = writeAnswers.edge(
      {
        id: EDGE,
        from_id: HELD.id,
        to_id: QUIET.id,
        version: 2,
        properties: { weight: 2 },
      },
      200,
    );
    // A read that lags the stream answers the edge as it was at 2.
    server.copyAnswer("GET", `/edges/${EDGE}`, atTwo);
    let sends = 0;
    server.answer("PATCH", /^\/edges\/[^/]+$/, () => {
      sends += 1;
      return sends === 1 ? answers.dropped() : atTwo;
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await editEdge(device, { weight: 2 }, 1);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const report = await drained(device);
    expect(report.verdicts.map((entry) => entry.verdict)).toEqual(["accepted"]);
    const edges = await device.edgesFrom(HELD.id);
    const stored = edges.ok
      ? edges.value.find((row) => row.id === EDGE)
      : undefined;
    expect(
      [stored?.version, stored?.properties],
      "the copy took an edge read at 2 over the edge at 3 the stream had brought",
    ).toEqual([3, { weight: 2, color: "red" }]);
  });

  it("holds the edge a fresh read returns where it differs from the edge the answer carried", async () => {
    harness = await startHarness("edge-fresh-read");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const edge = (version: number, properties: Record<string, unknown>) =>
      writeAnswers.edge(
        {
          id: EDGE,
          from_id: HELD.id,
          to_id: QUIET.id,
          version,
          properties,
        },
        200,
      );
    server.answer("PATCH", `/edges/${EDGE}`, edge(2, { weight: 2 }));
    // Another device wrote between the answer and the read.
    server.copyAnswer(
      "GET",
      `/edges/${EDGE}`,
      edge(3, { weight: 2, color: "red" }),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await editEdge(device, { weight: 2 }, 1);
    const report = await drained(device);
    expect(report.verdicts.map((entry) => entry.verdict)).toEqual(["accepted"]);
    const edges = await device.edgesFrom(HELD.id);
    const stored = edges.ok
      ? edges.value.find((row) => row.id === EDGE)
      : undefined;
    expect(
      [stored?.version, stored?.properties],
      "the copy took the edge the answer carried over the edge the read after it returned",
    ).toEqual([3, { weight: 2, color: "red" }]);
  });

  it("keeps the later item a catch-up brought where the read after an answer returns an older one", async () => {
    harness = await startHarness("read-older-than-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const atFour = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "first" },
    });
    const { edges: _four, ...four } = atFour;
    const { edges: _five, ...five } = wireItem({
      id: HELD.id,
      version: HELD.version + 2,
      properties: { title: "elsewhere", body: "first" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("12", [
        copyItemEvent("11", "item.updated", four),
        copyItemEvent("12", "item.updated", five),
      ]),
    );
    // A read that lags the stream answers the item as it was at 4.
    server.copyAnswer("GET", `/items/${HELD.id}`, answers.updated(atFour));
    let sends = 0;
    server.answer("PATCH", /^\/items\/[^/]+$/, () => {
      sends += 1;
      return sends === 1 ? answers.dropped() : answers.updated(atFour);
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    const report = await drained(device);
    expect(report.verdicts.map((entry) => entry.verdict)).toEqual(["accepted"]);
    const read = await device.get(HELD.id);
    expect(
      read.ok ? [read.value.version, read.value.properties.title] : [],
      "the copy took an item read at 4 over the item at 5 the stream had brought",
    ).toEqual([HELD.version + 2, "elsewhere"]);
  });

  it("never changes the body of an edit that went out unanswered when a write ahead of it lands", async () => {
    harness = await hydratedHarness("sent-body-kept", { items: rows() });
    const { device, server } = harness;
    const first = await device.update(HELD.id, {
      properties: { body: "first" },
      version: HELD.version,
    });
    await edit(device, HELD.id, { title: "second" }, HELD.version);
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    // The first edit's key is answered as spent, which blocks it, so the
    // second goes as it stands and meets a busy server. Released, the first
    // goes again under a fresh key and lands at 4.
    let currentRow = wireItem({
      id: HELD.id,
      version: HELD.version,
      properties: { title: "held", body: "held" },
    });
    server.copyAnswer("GET", `/items/${HELD.id}`, () =>
      answers.updated(currentRow),
    );
    let version = HELD.version;
    let patches = 0;
    server.answer("PATCH", /^\/items\/[^/]+$/, (request) => {
      patches += 1;
      if (patches === 1) return answers.keyReused();
      if (patches === 2) return answers.serverFault();
      version += 1;
      const sent = JSON.parse(request.body) as {
        properties: Record<string, unknown>;
      };
      currentRow = wireItem({
        id: HELD.id,
        version,
        properties: { title: "held", body: "held", ...sent.properties },
      });
      return answers.updated(currentRow);
    });
    expect((await device.drain()).ok).toBe(true);
    const released = await device.release({ id: first.value.id });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    const report = await drained(device);

    const sent = server.requests.filter(
      (request) => request.method === "PATCH",
    );
    const [, secondSent, firstAgain, secondAgain] = sent;
    // The witness: the first landed at 4, the version after the second's
    // base, which would move an edit behind it that had not gone out.
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(
      (JSON.parse(firstAgain?.body ?? "{}") as { version?: number }).version,
    ).toBe(HELD.version);
    expect(secondAgain?.headers["idempotency-key"]).toBe(
      secondSent?.headers["idempotency-key"],
    );
    expect(
      secondAgain?.body,
      "a body that went out under its key was moved onto the answer to a write ahead of it, and a server answering the key from its record would refuse it as the key reused",
    ).toBe(secondSent?.body);
  });

  it("never moves an edit made on the version a catch-up brought back onto an older answer", async () => {
    harness = await startHarness("edit-not-moved-back");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const at = (version: number, properties: Record<string, unknown>) => {
      const { edges: _edges, ...row } = wireItem({
        id: HELD.id,
        version,
        properties,
      });
      return row;
    };
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("12", [
        copyItemEvent(
          "11",
          "item.updated",
          at(4, { title: "held", body: "first" }),
        ),
        copyItemEvent(
          "12",
          "item.updated",
          at(5, { title: "elsewhere", body: "first" }),
        ),
      ]),
    );
    const replayed = answers.updated(
      wireItem({
        id: HELD.id,
        version: 4,
        properties: { title: "held", body: "first" },
      }),
    );
    let currentRow = wireItem({
      id: HELD.id,
      version: 5,
      properties: { title: "elsewhere", body: "first" },
    });
    server.copyAnswer("GET", `/items/${HELD.id}`, () =>
      answers.updated(currentRow),
    );
    let sends = 0;
    server.answer("PATCH", /^\/items\/[^/]+$/, (request) => {
      sends += 1;
      if (sends === 1) return answers.dropped();
      if (sends === 2 && replayed.kind === "json") {
        return { ...replayed, headers: { "Idempotency-Replayed": "true" } };
      }
      const sent = JSON.parse(request.body) as {
        properties: Record<string, unknown>;
      };
      currentRow = wireItem({
        id: HELD.id,
        version: 6,
        properties: { title: "elsewhere", body: "first", ...sent.properties },
      });
      return answers.updated(currentRow);
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.drain()).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(true);
    await edit(device, HELD.id, { notes: "later" }, HELD.version + 2);
    const report = await drained(device);
    // The witness: the answer ahead of it was the replay, at 4.
    expect(report.verdicts.map((entry) => entry.replayed)).toEqual([
      true,
      false,
    ]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "an edit based on the version a catch-up brought was moved back onto an older answer",
    ).toEqual([HELD.version, HELD.version, HELD.version + 2]);
  });

  it("sends an edit made after a catch-up back onto the base of the edit it was made against where that one conflicted", async () => {
    harness = await startHarness("edit-after-catch-up-behind-conflict");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    // Another device's body, which the copy takes in while its own first
    // edit of the body is still waiting, and lays that edit back over.
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.catchUp()).ok).toBe(true);
    const shown = await device.get(HELD.id);
    // The witness: the copy is on the other device's version and shows the
    // first edit, so the second is made against that edit's body.
    expect(
      shown.ok ? [shown.value.version, shown.value.properties.body] : [],
    ).toEqual([HELD.version + 1, "first"]);
    // It also sets the title, which the server did not set aside, so it is
    // an edit of the item rather than of the copy the first one makes.
    await edit(
      device,
      HELD.id,
      { title: "second", body: "second" },
      HELD.version + 1,
    );
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { body: "theirs" });
    const report = await drained(device);

    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "conflicted",
      "conflicted",
    ]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit went out on the version the catch-up brought, where the server takes its body over the other device's, which this device never read",
    ).toEqual([HELD.version, HELD.version]);
    expect(
      door.rows.get(HELD.id)?.properties.body,
      "the other device's body is on no item and in no copy",
    ).toBe("theirs");
    expect(copies(door)).toEqual(["first", "second"]);
  });

  it("sends an edit made after a catch-up that shares no property with a conflicted one ahead of it on its own base", async () => {
    harness = await startHarness("edit-after-catch-up-apart-from-conflict");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.catchUp()).ok).toBe(true);
    // Made on the version the catch-up brought, and carrying nothing the
    // first edit carries, so everything it carries it read from the server.
    await edit(device, HELD.id, { title: "second" }, HELD.version + 1);
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { body: "theirs" });
    const report = await drained(device);

    expect(verdictsOf(report, "update_item", HELD.id)[0]).toBe("conflicted");
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "an edit that shares nothing with the conflicted one ahead of it was moved back onto that one's base",
    ).toEqual([HELD.version, HELD.version + 1]);
    expect(
      door.rows.get(HELD.id)?.properties.title,
      "the title the person set did not land",
    ).toBe("second");
    expect(copies(door)).toEqual(["first"]);
  });

  it("sends an edit made against the body a conflicted one set aside to the copy the server wrote, not to the item", async () => {
    harness = await hydratedHarness("edit-follows-copy", { items: rows() });
    const { device } = harness;
    // Both made before any drain, the second against the first's body laid
    // over the copy.
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(device, HELD.id, { body: "second" }, HELD.version);
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { body: "theirs" });
    const report = await drained(device);

    // The witness: the second edit sent to the item, on the version the
    // first went out on, conflicts again and the server writes a second copy.
    const control = newDoor();
    elsewhere(control, HELD.id, { body: "theirs" });
    for (const body of ["first", "second"]) {
      control.update(
        HELD.id,
        { properties: { body }, version: HELD.version },
        { resolve: true },
      );
    }
    expect(copies(control)).toEqual(["first", "second"]);
    const edits = report.verdicts.filter(
      (entry) => entry.kind === "update_item",
    );
    expect(edits.map((entry) => entry.verdict)).toEqual([
      "conflicted",
      "accepted",
    ]);
    const copy = edits[0]?.conflicted_copy_id;
    expect(
      edits[1]?.item_id,
      "the edit made against the body the server set aside was not sent as an edit of the copy holding it",
    ).toBe(copy);
    expect(
      copies(door),
      "the person's text is spread over two copies, the first holding a body they had moved past",
    ).toEqual(["second"]);
    expect(sentOn(harness, `/items/${HELD.id}`)).toEqual([HELD.version]);
    expect(
      sentOn(harness, `/items/${String(copy)}`),
      "the edit was not sent on the version the server wrote the copy at",
    ).toEqual([1]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("theirs");
    const held = await device.get(HELD.id);
    expect(
      held.ok ? held.value.properties.body : held,
      "the copy still shows on the item an edit that went to the conflicted copy",
    ).toBe("theirs");
  });

  it("sends each edit made after a catch-up against the body a conflicted one set aside to the copy, each on the answer ahead of it", async () => {
    harness = await startHarness("edits-follow-copy-after-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.catchUp()).ok).toBe(true);
    // Made on the version the catch-up brought, each against the body of the
    // edit before it laid over the copy.
    await edit(device, HELD.id, { body: "second" }, HELD.version + 1);
    await edit(device, HELD.id, { body: "third" }, HELD.version + 1);
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { body: "theirs" });
    const report = await drained(device);

    const edits = report.verdicts.filter(
      (entry) => entry.kind === "update_item",
    );
    expect(edits.map((entry) => entry.verdict)).toEqual([
      "conflicted",
      "accepted",
      "accepted",
    ]);
    const copy = edits[0]?.conflicted_copy_id;
    expect(
      edits.slice(1).map((entry) => entry.item_id),
      "an edit made against the body the server set aside was not sent as an edit of the copy holding it",
    ).toEqual([copy, copy]);
    expect(sentOn(harness, `/items/${HELD.id}`)).toEqual([HELD.version]);
    expect(
      sentOn(harness, `/items/${String(copy)}`),
      "the third edit did not go on the version the second was answered with",
    ).toEqual([1, 2]);
    expect(copies(door)).toEqual(["third"]);
    expect(door.rows.get(HELD.id)?.properties.body).toBe("theirs");
  });

  it("sends an edit said to be read on an earlier version to the item, not to the copy a conflicted one ahead of it made", async () => {
    harness = await startHarness("as-read-edit-stays-off-copy");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    const { edges: _edges, ...theirs } = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "held", body: "theirs" },
    });
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [copyItemEvent("11", "item.updated", theirs)]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.catchUp()).ok).toBe(true);
    // Said to be read on the version the first edit was made on, so the copy
    // cannot tell whether its editor read the first edit's body.
    const queued = await device.update(HELD.id, {
      properties: { body: "second" },
      version: HELD.version,
      asRead: true,
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { body: "theirs" });
    const report = await drained(device);

    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "conflicted",
      "conflicted",
    ]);
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "an edit that may not have read the body the server set aside was sent to the copy, where it would replace that body",
    ).toEqual([HELD.version, HELD.version]);
    expect(copies(door)).toEqual(["first", "second"]);
  });

  const keptOffCopy: Array<{
    kind: string;
    first: Record<string, unknown>;
    theirs: Record<string, unknown>;
    second: Edit;
    follows: boolean;
    /** The field the type names as its `link_field`, which is also kept in both copies. */
    link?: string;
  }> = [
    // The witness: the same edit with none of the conditions below.
    {
      kind: "and nothing else to the copy",
      first: { body: "first" },
      theirs: { body: "theirs" },
      second: { properties: { body: "second" } },
      follows: true,
    },
    {
      kind: "queued exact to the item",
      first: { body: "first" },
      theirs: { body: "theirs" },
      second: { properties: { body: "second" }, exact: true },
      follows: false,
    },
    {
      kind: "as the whole properties to the item",
      first: { body: "first" },
      theirs: { body: "theirs" },
      second: { properties: { title: "held", body: "second" }, replace: true },
      follows: false,
    },
    {
      kind: "that also moves its tier to the item",
      first: { body: "first" },
      theirs: { body: "theirs" },
      second: { properties: { body: "second" }, tier: "feed" },
      follows: false,
    },
    {
      kind: "that changes a field the server settled last writer wins to the item",
      first: { title: "one", body: "first" },
      theirs: { title: "theirs", body: "theirs" },
      second: { properties: { title: "two" } },
      follows: false,
    },
    // The witness: the same edit, which leaves the link as it read it.
    {
      kind: "that leaves the type's link as it read it to the copy",
      first: { body: "first", notes: "a" },
      theirs: { body: "theirs", notes: "theirs" },
      second: { properties: { body: "second", notes: "a" } },
      follows: true,
      link: "notes",
    },
    {
      kind: "that changes the type's link to the item",
      first: { body: "first", notes: "a" },
      theirs: { body: "theirs", notes: "theirs" },
      second: { properties: { body: "second", notes: "b" } },
      follows: false,
      link: "notes",
    },
  ];

  /** The scripted catalog with `core.note` naming `field` as its link. */
  function catalogLinkedBy(field: string): Answer {
    return {
      kind: "json",
      status: 200,
      body: {
        data: SCRIPTED_TYPES.map((type) =>
          type.id === "core.note" ? { ...type, link_field: field } : type,
        ),
        next_cursor: null,
      },
    };
  }

  it.each(keptOffCopy)(
    "sends an edit made over a conflicted one's values $kind",
    async ({ first, theirs, second, follows, link }) => {
      harness = await hydratedHarness("edit-kept-off-copy", {
        items: rows(),
        ...(link === undefined ? {} : { catalog: catalogLinkedBy(link) }),
      });
      const { device } = harness;
      await edit(device, HELD.id, first, HELD.version);
      const queued = await device.update(HELD.id, {
        ...second,
        version: HELD.version,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      const door = scriptDoor(
        harness,
        link === undefined ? {} : { linkField: link },
      );
      elsewhere(door, HELD.id, theirs);
      const report = await drained(device);

      const edits = report.verdicts.filter(
        (entry) => entry.kind === "update_item",
      );
      expect(edits[0]?.verdict).toBe("conflicted");
      const copy = edits[0]?.conflicted_copy_id;
      expect(copy, "the first edit made no conflicted copy").toBeTruthy();
      expect(
        edits[1]?.item_id,
        follows
          ? "an edit made over the body the server set aside, and nothing else, was not sent to the copy holding it"
          : "an edit the copy does not continue was sent to it",
      ).toBe(follows ? copy : HELD.id);
      expect(sentOn(harness, `/items/${String(copy)}`)).toEqual(
        follows ? [1] : [],
      );
    },
  );

  it("holds a second metadata replace, and a restore, behind the write of the item ahead that had no answer", async () => {
    harness = await hydratedHarness("row-writes-behind-unanswered", {
      items: rows(),
    });
    const { device, server } = harness;
    const first = await device.replaceTags(HELD.id, ["one"]);
    const second = await device.replaceTags(HELD.id, ["two"]);
    const deleted = await device.deleteItem(QUIET.id);
    const restored = await device.restoreItem(QUIET.id);
    for (const queued of [first, second, deleted, restored]) {
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }
    if (!first.ok || !deleted.ok) return;
    // The first write goes out and its answer is lost, which ends the pass
    // before the delete goes (`queue-and-verdicts/environmental-ends-pass`).
    scriptWrites(server, { tags: [answers.dropped()] });
    server.answer("DELETE", /^\/items\/[^/]+$/, answers.dropped());
    expect((await device.drain()).ok).toBe(true);

    const queue = await queueOf(device);
    const behind = (kind: string) => queue.find((row) => row.kind === kind);
    const replaces = queue.filter((row) => row.kind === "replace_tags");
    expect(
      [replaces[1]?.verdict, replaces[1]?.follows],
      "the second replace went out beside the first, which had no answer",
    ).toEqual(["blocked", first.value.id]);
    expect(
      [behind("restore_item")?.verdict, behind("restore_item")?.follows],
      "the restore went out beside the delete, which had no answer",
    ).toEqual(["blocked", deleted.value.id]);
    // The witness: the first write went out.
    expect(
      server.requests.map((request) => `${request.method} ${request.pathname}`),
    ).toEqual(expect.arrayContaining([`PUT /items/${HELD.id}/tags`]));
    expect(
      server.requests.filter(
        (request) =>
          request.pathname === `/items/${HELD.id}/tags` ||
          request.pathname === `/items/${QUIET.id}/restore`,
      ),
    ).toHaveLength(1);
  });

  it("holds an edit behind a dead one released and sent again without an answer", async () => {
    harness = await hydratedHarness("edit-behind-released-dead", {
      items: rows(),
    });
    const { device, server } = harness;
    const first = await device.update(HELD.id, {
      properties: { body: "first" },
      version: HELD.version,
    });
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    // Five answers the device cannot read make the first dead; the next
    // send of it, after its release, is cut off.
    const unreadable: Answer = {
      kind: "json",
      status: 200,
      body: { nothing: "a device can read" },
    };
    let sends = 0;
    server.answer("PATCH", /^\/items\/[^/]+$/, () => {
      sends += 1;
      return sends <= 5 ? unreadable : answers.dropped();
    });
    for (let pass = 0; pass < 5; pass += 1) {
      expect((await device.drain()).ok).toBe(true);
    }
    const dead = (await queueOf(device)).find(
      (row) => row.id === first.value.id,
    );
    expect(dead?.verdict).toBe("dead");
    // Queued behind the dead edit, which a release can send again.
    await edit(device, HELD.id, { title: "second" }, HELD.version);
    const released = await device.release({ id: first.value.id });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    expect((await device.drain()).ok).toBe(true);

    const second = (await queueOf(device)).find(
      (row) => row.kind === "update_item" && row.id !== first.value.id,
    );
    expect(
      [second?.verdict, second?.reason, second?.follows],
      "the edit queued behind a dead one went out beside it once it was released, while it had no answer",
    ).toEqual(["blocked", "awaiting_dependency", first.value.id]);
    // The witness: the released edit went out again.
    expect(sends).toBe(6);
  });

  it("sends an edit on its own base where another device touched only the later of the two properties it changed", async () => {
    harness = await hydratedHarness("edit-two-properties-behind-merge", {
      items: rows(),
    });
    const { device } = harness;
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    await edit(
      device,
      HELD.id,
      { body: "second", notes: "mine" },
      HELD.version,
    );
    const door = scriptDoor(harness);
    // Another device sets notes, the second of the two properties the later
    // edit changed, and the first edit is merged over it.
    elsewhere(door, HELD.id, { notes: "theirs" });
    const report = await drained(device);

    expect(verdictsOf(report, "update_item", HELD.id)[0]).toBe("accepted");
    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the later edit went onto an answer holding notes it never read, checked on its first property alone",
    ).toEqual([HELD.version, HELD.version]);
    expect(
      door.rows.get(HELD.id)?.properties.notes,
      "the other device's notes were overwritten by an edit that never read them",
    ).toBe("theirs");
  });

  it("says in words what the writes of an attached or added file wait on, counting writes queued before them", async () => {
    harness = await hydratedHarness("queue-text-attach", { items: rows() });
    const { device } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    expect(note.ok, JSON.stringify(note)).toBe(true);
    if (!note.ok) return;
    const attached = await device.text([
      "items",
      "attach",
      note.value.item_id ?? "n",
      fileOf("scan.txt", "scanned\n"),
    ]);
    expect(attached.ok, JSON.stringify(attached)).toBe(true);
    if (!attached.ok) return;
    // The witness: the edge waits on the note's create, which the attach did
    // not queue, and on the file's.
    const edge = (await queueOf(device)).find(
      (row) => row.kind === "create_edge",
    );
    expect(edge?.depends_on).toHaveLength(2);
    expect(edge?.depends_on).toContain(note.value.id);
    expect(
      attached.value.split("\n").find((text) => text.startsWith("create_edge")),
      "the attach did not count the create queued before it among what its edge waits on",
    ).toContain("waiting on 2 writes");
    const before = new Set((await queueOf(device)).map((row) => row.id));
    const added = await device.text([
      "items",
      "add",
      fileOf("loose.txt", "loose\n"),
    ]);
    expect(added.ok, JSON.stringify(added)).toBe(true);
    if (!added.ok) return;
    const loose = (await queueOf(device)).find(
      (row) => row.kind === "create_item" && !before.has(row.id),
    );
    expect(loose?.depends_on, JSON.stringify(loose)).toHaveLength(1);
    const lines = added.value.split("\n");
    expect(
      lines.find((text) => text.startsWith("upload_blob")),
      added.value,
    ).not.toContain("waiting on");
    expect(
      lines.find((text) => text.startsWith("create_item")),
      added.value,
    ).toContain(`waiting on ${loose?.depends_on[0] ?? "the upload"}`);
  });

  it("says in words which writes hold a queued write", async () => {
    harness = await hydratedHarness("queue-text", { items: rows() });
    const { device } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    expect(note.ok, JSON.stringify(note)).toBe(true);
    if (!note.ok) return;
    const queued = await device.text([
      "items",
      "update",
      note.value.item_id ?? "n",
      "--properties",
      JSON.stringify({ body: "edited" }),
      "--version",
      "0",
    ]);
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (!queued.ok) return;
    expect(queued.value).toContain(
      "waiting on 1 write(s) it cannot go without",
    );
    expect(queued.value).toContain(
      `after ${note.value.id}, the write ahead of it to the same item or edge`,
    );
    const listed = await device.text(["queue"]);
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    const line = listed.value
      .split("\n")
      .find((text) => text.startsWith("update_item"));
    expect(line).toContain(`waiting on ${note.value.id}`);
    expect(line).toContain(`after ${note.value.id}`);
    // The witness: the create itself waits on nothing and follows nothing.
    const create = listed.value
      .split("\n")
      .find((text) => text.startsWith("create_item"));
    expect(create).not.toContain("waiting on");
    expect(create).not.toContain("after");
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: note.value.item_id!,
            version: 1,
            properties: { title: "made here", body: "made here" },
          }),
        ),
      ],
      create: [
        answers.created(
          wireItem({
            id: note.value.item_id!,
            version: 1,
            properties: { title: "made here", body: "made here" },
          }),
        ),
      ],
      update: [{ kind: "drop" }],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    const history = await device.queue();
    expect(history.ok).toBe(true);
    if (!history.ok) return;
    expect(
      history.value.find((write) => write.kind === "update_item")?.depends_on,
    ).toContain(note.value.id);
    const afterAnswer = await device.text(["queue"]);
    expect(afterAnswer.ok).toBe(true);
    if (!afterAnswer.ok) return;
    expect(
      afterAnswer.value
        .split("\n")
        .find((text) => text.startsWith("update_item")),
    ).not.toContain("waiting on");
  });

  it("sends an edit made after a catch-up on the version the edit ahead of it was answered with", async () => {
    harness = await startHarness("edit-after-catch-up");
    const { device, server } = harness;
    scriptHydration(server, { head: "10", items: rows() });
    // Another device's edit, which the copy takes in while its own first
    // edit is still waiting.
    server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent(
          "11",
          "item.updated",
          wireItem({
            id: HELD.id,
            version: HELD.version + 1,
            properties: { title: "elsewhere", body: "held" },
          }),
        ),
      ]),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    await edit(device, HELD.id, { body: "first" }, HELD.version);
    expect((await device.catchUp()).ok).toBe(true);
    // Made on the copy as it now stands: the other device's title, and the
    // first edit laid over it.
    await edit(device, HELD.id, { body: "second" }, HELD.version + 1);
    const door = scriptDoor(harness);
    elsewhere(door, HELD.id, { title: "elsewhere" });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${HELD.id}`),
      "the second edit went out on the version the catch-up brought rather than the one the first edit came back with, and collides with the device's own first edit",
    ).toEqual([HELD.version, HELD.version + 2]);
    expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
      "accepted",
      "accepted",
    ]);
    expect(door.rows.get(HELD.id)?.properties).toEqual({
      title: "elsewhere",
      body: "second",
    });
  });

  it("sends an edit of its own create on the version the create was based on where the server applied it over another device's write", async () => {
    harness = await hydratedHarness("edit-behind-merged-create", {
      items: rows(),
    });
    const { device } = harness;
    // A create carrying the natural key of an item the copy holds, conditional
    // on the version it holds, and a whole-document edit of it behind.
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
      properties: { title: "held", body: "created" },
    });
    // The control: a create nobody else writes, with an edit behind it.
    const fresh = await device.create({
      type: "core.note",
      properties: { title: "fresh", body: "fresh" },
    });
    expect(keyed.ok && fresh.ok).toBe(true);
    if (!keyed.ok || !fresh.ok) return;
    await edit(
      device,
      keyed.value.item_id ?? "k",
      { title: "held", body: "edited", notes: "mine" },
      0,
    );
    await edit(
      device,
      fresh.value.item_id ?? "f",
      { title: "fresh", body: "edited" },
      0,
    );
    const door = scriptDoor(harness);
    // Before anything is sent, another device sets the item's notes, which
    // the edit sets too. The create changes the body alone, so the server
    // merges it over that and answers it accepted, a version past the one
    // after its base.
    elsewhere(door, KEYED.id, { notes: "elsewhere" });
    const report = await drained(device);

    expect(
      sentOn(harness, `/items/${fresh.value.item_id ?? "f"}`),
      "the edit behind a create did not move onto the create's answer, so nothing below is about which answers it moves onto",
    ).toEqual([1]);
    expect(
      verdictsOf(report, "create_item", KEYED.id),
      "the create did not land on the item its natural key names, merged over the other device's notes",
    ).toEqual(["accepted"]);
    expect(
      sentOn(harness, `/items/${KEYED.id}`),
      "the edit behind a create the server merged over another device's write moved onto that answer, which holds notes this device never read, so the server took the edit's notes over them",
    ).toEqual([KEYED.version]);
    // The other device's notes survive, and so does the create's body: the
    // edit's changes to both are set aside in a copy.
    expect(
      door.rows.get(KEYED.id)?.properties,
      "the other device's notes were overwritten by an edit that never read them",
    ).toEqual({ title: "held", body: "created", notes: "elsewhere" });
    expect(verdictsOf(report, "update_item", KEYED.id)).toEqual(["conflicted"]);
    expect(copies(door)).toEqual(["edited"]);
  });

  it("sends an edit of its own create on the answer where the server applied it over another device's write that left what the edit changed alone", async () => {
    harness = await hydratedHarness("edit-behind-merged-create-apart", {
      items: rows(),
    });
    const { device } = harness;
    const created = {
      type: "core.note",
      source: SERVED_SOURCE,
      properties: { title: "held", body: "created" },
    };
    const keyed = await device.create({
      ...created,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
    });
    expect(keyed.ok, JSON.stringify(keyed)).toBe(true);
    if (!keyed.ok) return;
    await edit(device, keyed.value.item_id ?? "k", { body: "edited" }, 0);
    const door = scriptDoor(harness);
    // A write the edit does not touch, so the answer to the create still holds
    // what the edit was made against.
    elsewhere(door, KEYED.id, { notes: "elsewhere" });
    const report = await drained(device);

    // The witness: sent on the version the create was based on, the edit
    // collides with the create's own body and is set aside in a copy.
    const control = newDoor();
    elsewhere(control, KEYED.id, { notes: "elsewhere" });
    control.create({
      ...created,
      source_id: KEYED.sourceId,
      version: KEYED.version,
    });
    control.update(
      KEYED.id,
      { properties: { body: "edited" }, version: KEYED.version },
      { resolve: true },
    );
    expect(copies(control)).toEqual(["edited"]);

    expect(verdictsOf(report, "create_item", KEYED.id)).toEqual(["accepted"]);
    expect(
      sentOn(harness, `/items/${KEYED.id}`),
      "the edit went out on the version the create was based on, though the answer to the create held the body the edit was made against",
    ).toEqual([KEYED.version + 2]);
    expect(verdictsOf(report, "update_item", KEYED.id)).toEqual(["accepted"]);
    expect(copies(door)).toEqual([]);
    expect(door.rows.get(KEYED.id)?.properties).toEqual({
      title: "held",
      body: "edited",
      notes: "elsewhere",
    });
  });

  it("adopts the fresh certified item after a create is refused with version_conflict", async () => {
    harness = await hydratedHarness("keyed-create-stale", { items: rows() });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      version: KEYED.version,
      properties: { title: "mine", body: "mine" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const minted = created.value.item_id ?? "";
    expect(
      (await device.get(minted)).ok,
      "the item the create was queued as was not held, so its absence below says nothing",
    ).toBe(true);

    // Another device has moved the item on twice since this copy read it,
    // and the server still holds the version the create was based on.
    const theirs = {
      id: KEYED.id,
      version: KEYED.version + 2,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: KEYED.sourceId,
      type: "core.note",
    };
    scriptWrites(server, {
      create: [
        answers.versionConflict(
          theirs,
          {
            ...theirs,
            version: KEYED.version,
            properties: { title: "held", body: "held" },
          },
          ["body", "title"],
          { fields: {}, default: "last_writer_wins" },
        ),
      ],
      // The witness: a read of the item would bring the newer one.
      read: [answers.updated(wireItem(theirs))],
    });
    const report = await drained(device);

    const verdict = report.verdicts.find(
      (entry) => entry.id === created.value.id,
    );
    expect([verdict?.verdict, verdict?.reason, verdict?.item_id]).toEqual([
      "refused",
      "version_conflict",
      KEYED.id,
    ]);
    expect((await device.get(minted)).ok).toBe(false);
    const holding = await device.get(KEYED.id);
    expect(holding.ok, JSON.stringify(holding)).toBe(true);
    if (!holding.ok) return;
    expect(
      [holding.value.version, holding.value.properties],
      "the copy did not adopt the fresh certified item after settling the original refusal",
    ).toEqual([theirs.version, theirs.properties]);
  });

  it("sends an edit of its own create on the version that create made where the server answers a repeat of it", async () => {
    harness = await hydratedHarness("edit-behind-repeated-create", {
      items: rows(),
    });
    const { device, server } = harness;
    const note = await device.create({
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    // The control: a create carrying a natural key and no version, which
    // lands on the item the key names and is answered at that item's next
    // version.
    const keyed = await device.create({
      type: "core.note",
      source: SERVED_SOURCE,
      sourceId: KEYED.sourceId,
      properties: { title: "held", body: "created" },
    });
    expect(note.ok && keyed.ok).toBe(true);
    if (!note.ok || !keyed.ok) return;
    const id = note.value.item_id ?? "n";
    await edit(device, id, { title: "made here", body: "edited" }, 0);
    await edit(device, keyed.value.item_id ?? "k", { body: "edited" }, 0);
    // And an edge made here, edited before its create is answered, of a type
    // other than the held edge between the same items.
    const link = await device.createEdge({
      source: HELD.id,
      target: QUIET.id,
      type: "about",
    });
    expect(link.ok).toBe(true);
    if (!link.ok) return;
    const linkId = link.value.edge_id ?? "e";
    const linkEdit = await device.updateEdge(linkId, {
      properties: { weight: 2 },
      version: 0,
    });
    expect(linkEdit.ok, JSON.stringify(linkEdit)).toBe(true);
    // The server took this create long ago and another device has edited
    // the item since, so it answers the create as a repeat, with the item as
    // it stands and nothing written.
    const door = scriptDoor(harness);
    door.create({
      id,
      type: "core.note",
      properties: { title: "made here", body: "made here" },
    });
    elsewhere(door, id, { title: "elsewhere" });
    // The edge likewise: taken long ago, edited twice since elsewhere, and
    // answered as a repeat with the edge as it stands. An edit of it on any
    // other version is refused naming the edge.
    const linkNow = {
      id: linkId,
      from_id: HELD.id,
      to_id: QUIET.id,
      edge_type: "about",
      version: 3,
      properties: { weight: 5 },
    };
    server.answer("POST", "/edges", writeAnswers.edgeRepeated(linkNow));
    server.copyAnswer(
      "GET",
      `/edges/${linkId}`,
      writeAnswers.edge(linkNow, 200),
    );
    server.answer("PATCH", /^\/edges\/[^/]+$/, (request) =>
      (JSON.parse(request.body) as { version: number }).version ===
      linkNow.version
        ? writeAnswers.edge(
            { ...linkNow, version: 4, properties: { weight: 2 } },
            200,
          )
        : answers.edgeVersionConflict(wireEdge(linkNow)),
    );
    const report = await drained(device);

    expect(
      sentOn(harness, `/edges/${linkId}`),
      "the edit behind an edge the server answered as a repeat moved onto the edge as it stands, which holds a weight another device wrote since, so the server took the edit over it",
    ).toEqual([1]);
    expect(verdictsOf(report, "update_edge", HELD.id)).toEqual(["blocked"]);
    expect(
      (await queueOf(device)).find(
        (row) => row.kind === "update_edge" && row.edge_id === linkId,
      )?.reason,
    ).toBe("conflict_unresolved");
    // Both repeats are reported as answered from what the server already
    // held; the upsert beside them, which wrote, is not.
    const replayed = (kind: string, itemId: string): boolean | undefined =>
      report.verdicts.find(
        (entry) => entry.kind === kind && entry.item_id === itemId,
      )?.replayed;
    expect([
      replayed("create_item", id),
      replayed("create_edge", HELD.id),
      replayed("create_item", KEYED.id),
    ]).toEqual([true, true, false]);
    expect(
      sentOn(harness, `/items/${KEYED.id}`),
      "the edit behind a create did not move onto the create's answer, so nothing below is about which answers it moves onto",
    ).toEqual([KEYED.version + 1]);
    expect(
      sentOn(harness, `/items/${id}`),
      "the edit behind a create the server answered as a repeat moved onto the item as it stands, which holds a title another device wrote since, so the server took the edit's title over it",
    ).toEqual([1]);
    expect(verdictsOf(report, "update_item", id)).toEqual(["accepted"]);
    expect(door.rows.get(id)?.properties).toEqual({
      title: "elsewhere",
      body: "edited",
    });
  });

  describe("an edit made against an earlier read", () => {
    /** The item at 4, retitled by another device, as the copy catches it up. */
    const AT_FOUR = { title: "theirs", body: "held" };

    /**
     * A copy that read the item at 3 and has caught up to 4, and a door where
     * `change` is what the other device wrote to make 4.
     */
    async function caughtUp(
      label: string,
      change: Record<string, unknown>,
    ): Promise<{ run: Harness; device: DeviceUnderTest; door: FolderDoor }> {
      const run = await startHarness(label);
      harness = run;
      const { device, server } = run;
      scriptHydration(server, { head: "10", items: rows() });
      const door = scriptDoor(run);
      elsewhere(door, HELD.id, change);
      const { edges: _edges, ...atFour } = wireItem({
        id: HELD.id,
        version: HELD.version + 1,
        properties: { title: "held", body: "held", ...change },
      });
      server.copyAnswer(
        "GET",
        "/events",
        copyReplay("11", [copyItemEvent("11", "item.updated", atFour)]),
      );
      expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
      expect((await device.catchUp()).ok).toBe(true);
      return { run, device, door };
    }

    async function copied(
      device: DeviceUnderTest,
    ): Promise<{ version: number; properties: Record<string, unknown> }> {
      const row = await device.get(HELD.id);
      expect(row.ok, JSON.stringify(row)).toBe(true);
      if (!row.ok) throw new Error("unreachable: the assertion above threw");
      return row.value;
    }

    it("sends an edit on the earlier version it says it read, where the copy has caught up since", async () => {
      const { run, device, door } = await caughtUp("edit-as-read", {
        title: AT_FOUR.title,
      });
      // What the editor holds: the item as read at 3, its body changed.
      const read = { title: "held", body: "mine" };

      // The witness: not said to be read, the same edit on 3 is refused,
      // because the copy holds 4 and nothing tells a read from a guess.
      const unsaid = await device.update(HELD.id, {
        properties: read,
        version: HELD.version,
      });
      expect(
        unsaid.ok ? "queued" : unsaid.refusal.code,
        "an edit on a version older than the copy's was queued without saying it was read, so the device cannot tell a read from a stale guess",
      ).toBe("invalid");
      for (const version of [0, HELD.version + 2]) {
        const unread = await device.update(HELD.id, {
          properties: read,
          version,
          asRead: true,
        });
        expect(
          unread.ok ? "queued" : unread.refusal.code,
          `an edit said it read version ${String(version)}, which is 0 or past the copy's, and was queued`,
        ).toBe("invalid");
      }

      const queued = await device.update(HELD.id, {
        properties: read,
        version: HELD.version,
        asRead: true,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      expect(
        await copied(device),
        "the copy did not lay the edit over the item whole, or moved its version before an answer",
      ).toMatchObject({ version: HELD.version + 1, properties: read });
      await drained(device);

      expect(
        sentOn(run, `/items/${HELD.id}`),
        "the edit went out on a version other than the one it read",
      ).toEqual([HELD.version]);
      const merged = { title: AT_FOUR.title, body: "mine" };
      expect(
        door.rows.get(HELD.id)?.properties,
        "the edit carried the title it read over the other device's retitle, or its body did not land",
      ).toEqual(merged);
      expect(await copied(device)).toMatchObject({
        version: HELD.version + 2,
        properties: merged,
      });
    });

    it("keeps both where another device changed the property an edit said it read", async () => {
      const { device, door } = await caughtUp("edit-as-read-collides", {
        body: "theirs",
      });
      const queued = await device.update(HELD.id, {
        properties: { body: "mine" },
        version: HELD.version,
        asRead: true,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      const report = await drained(device);

      expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
        "conflicted",
      ]);
      expect(
        door.rows.get(HELD.id)?.properties.body,
        "an edit made against an earlier read was taken over the body another device wrote since",
      ).toBe("theirs");
      expect(
        copies(door),
        "the body the edit carried was not kept in a copy beside the item",
      ).toEqual(["mine"]);
    });

    it("sends the edit made after one said to be read on that one's answer", async () => {
      const { run, device, door } = await caughtUp("edit-after-as-read", {
        title: AT_FOUR.title,
      });
      const first = await device.update(HELD.id, {
        properties: { body: "mine" },
        version: HELD.version,
        asRead: true,
      });
      expect(first.ok, JSON.stringify(first)).toBe(true);
      // The next save is based on the version the copy holds, with the first
      // laid over it, as any edit is.
      await edit(
        device,
        HELD.id,
        { body: "mine, then more" },
        HELD.version + 1,
      );
      const report = await drained(device);

      expect(
        verdictsOf(report, "update_item", HELD.id),
        "the second save was set against the first as though another device had written it",
      ).not.toContain("conflicted");
      expect(sentOn(run, `/items/${HELD.id}`)).toEqual([
        HELD.version,
        HELD.version + 2,
      ]);
      expect(door.rows.get(HELD.id)?.properties).toEqual({
        title: AT_FOUR.title,
        body: "mine, then more",
      });
    });
    it("never moves an edit said to be read onto the answer to an edit ahead of it", async () => {
      const { run, device, door } = await caughtUp("edit-as-read-behind-edit", {
        title: AT_FOUR.title,
      });
      // An edit on the version the copy holds, then one the editor says it
      // made against what it read at 3, the title as it read it.
      await edit(device, HELD.id, { body: "first" }, HELD.version + 1);
      const queued = await device.update(HELD.id, {
        properties: { title: "held", body: "mine" },
        version: HELD.version,
        asRead: true,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      await drained(device);

      expect(
        sentOn(run, `/items/${HELD.id}`),
        "the edit said to be read went out on the answer to the edit ahead of it, over a retitle it never read",
      ).toEqual([HELD.version + 1, HELD.version]);
      expect(
        door.rows.get(HELD.id)?.properties.title,
        "the title the editor read was taken over the other device's retitle",
      ).toBe(AT_FOUR.title);
    });

    it("moves an edit said to be read on the version the copy holds onto the answer ahead of it, as any edit", async () => {
      harness = await hydratedHarness("edit-as-read-held", { items: rows() });
      const run = harness;
      const { device } = run;
      const door = scriptDoor(run);
      for (const body of ["first", "second"]) {
        const queued = await device.update(HELD.id, {
          properties: { body },
          version: HELD.version,
          asRead: true,
        });
        expect(queued.ok, JSON.stringify(queued)).toBe(true);
      }
      const report = await drained(device);

      expect(
        sentOn(run, `/items/${HELD.id}`),
        "the second save on the held version was sent as it stood, against the first as though another device had written it",
      ).toEqual([HELD.version, HELD.version + 1]);
      expect(verdictsOf(report, "update_item", HELD.id)).toEqual([
        "accepted",
        "accepted",
      ]);
      expect(door.rows.get(HELD.id)?.properties.body).toBe("second");
    });

    /**
     * A note made in the copy and read there at version 0, its create then
     * answered at 1 and the answer cleared from the queue, as an app clears
     * what it has read. A catch-up replays what `later` holds by then.
     */
    async function madeAndAnswered(
      label: string,
      later: SseFrame[] = [],
    ): Promise<{
      run: Harness;
      device: DeviceUnderTest;
      door: FolderDoor;
      id: string;
    }> {
      const run = await startHarness(label);
      harness = run;
      const { device, server } = run;
      scriptHydration(server, { head: "10", items: rows() });
      server.copyAnswer("GET", "/events", () =>
        copyReplay(later.length === 0 ? "10" : "11", later),
      );
      const door = scriptDoor(run);
      expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
      const made = await device.create({
        type: "core.note",
        properties: { title: "made here", body: "made here" },
      });
      expect(made.ok, JSON.stringify(made)).toBe(true);
      if (!made.ok) throw new Error("unreachable: the assertion above threw");
      const id = made.value.item_id ?? "";
      const before = await device.get(id);
      expect(before.ok && before.value.version).toBe(0);
      await drained(device);
      const after = await device.get(id);
      expect(after.ok && after.value.version).toBe(1);
      expect((await device.forget()).ok).toBe(true);
      return { run, device, door, id };
    }

    it("sends an edit read at version 0 of its own create on the version that create made", async () => {
      const { run, device, door, id } = await madeAndAnswered(
        "edit-as-read-own-create",
      );
      const read = { title: "made here", body: "mine" };
      // The witness: not said to be read, an edit on 0 is refused, because
      // the copy holds 1.
      const unsaid = await device.update(id, { properties: read, version: 0 });
      expect(
        unsaid.ok ? "queued" : unsaid.refusal.code,
        "an edit on version 0 of an answered create was queued without saying it was read",
      ).toBe("invalid");

      const queued = await device.update(id, {
        properties: read,
        version: 0,
        asRead: true,
      });
      expect(
        queued.ok,
        `an edit read from the new item before its create was answered was refused: ${JSON.stringify(queued)}`,
      ).toBe(true);
      const report = await drained(device);

      expect(
        sentOn(run, `/items/${id}`),
        "the edit went out on a version other than the one its create made",
      ).toEqual([1]);
      expect(verdictsOf(report, "update_item", id)).toEqual(["accepted"]);
      expect(door.rows.get(id)?.properties).toEqual(read);
    });

    it("keeps both where another device changed the property an edit read at version 0 of its own create changed", async () => {
      const later: SseFrame[] = [];
      const { run, device, door, id } = await madeAndAnswered(
        "edit-as-read-own-create-collides",
        later,
      );
      elsewhere(door, id, { body: "theirs" });
      const { edges: _edges, ...atTwo } = wireItem({
        id,
        version: 2,
        properties: { title: "made here", body: "theirs" },
      });
      later.push(copyItemEvent("11", "item.updated", atTwo));
      expect((await device.catchUp()).ok).toBe(true);
      const caught = await device.get(id);
      expect(caught.ok && caught.value.version).toBe(2);

      const queued = await device.update(id, {
        properties: { body: "mine" },
        version: 0,
        asRead: true,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      const report = await drained(device);

      expect(sentOn(run, `/items/${id}`)).toEqual([1]);
      expect(verdictsOf(report, "update_item", id)).toEqual(["conflicted"]);
      expect(
        door.rows.get(id)?.properties.body,
        "an edit read before its create was answered was taken over the body another device wrote since",
      ).toBe("theirs");
      expect(
        copies(door),
        "the body the edit carried was not kept in a copy beside the item",
      ).toEqual(["mine"]);
    });

    /**
     * A note made in the copy and read there at version 0, its create
     * committed and its answer lost, so the copy still waits on it. A repeat
     * of the create is acknowledged with the item as it stands. A catch-up
     * replays what `later` holds by then.
     */
    async function madeAndUnanswered(
      label: string,
      later: SseFrame[],
    ): Promise<{
      run: Harness;
      device: DeviceUnderTest;
      door: FolderDoor;
      id: string;
    }> {
      const run = await startHarness(label);
      harness = run;
      const { device, server } = run;
      scriptHydration(server, { head: "10", items: rows() });
      server.copyAnswer("GET", "/events", () =>
        copyReplay(String(10 + later.length), later),
      );
      const door = newDoor();
      const created = (request: { body: string }) =>
        door.create(JSON.parse(request.body) as DoorCreate).answer;
      scriptWrites(server, {
        create: [
          (request) => {
            created(request);
            return answers.dropped();
          },
          created,
        ],
        update: [
          (request) =>
            door.update(
              request.pathname.split("/").at(-1) ?? "",
              JSON.parse(request.body) as {
                properties?: Record<string, unknown>;
                version: number;
              },
              { resolve: request.query.get("conflict") === "auto" },
            ),
        ],
        read: [
          (request) => door.read(request.pathname.split("/").at(-1) ?? ""),
        ],
      });
      expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
      const made = await device.create({
        type: "core.note",
        properties: { title: "made here", body: "made here" },
      });
      expect(made.ok, JSON.stringify(made)).toBe(true);
      if (!made.ok) throw new Error("unreachable: the assertion above threw");
      const id = made.value.item_id ?? "";
      await device.drain();
      expect(
        door.rows.get(id)?.version,
        "the create did not reach the door",
      ).toBe(1);
      const waiting = await device.get(id);
      expect(waiting.ok && waiting.value.version).toBe(0);
      const { edges: _edges, ...atOne } = door.wire(id);
      later.push(copyItemEvent("11", "item.created", atOne));
      return { run, device, door, id };
    }

    it("holds an edit read at version 0 of its own create that a catch-up brought before its answer, and sends it on the version that create made", async () => {
      const later: SseFrame[] = [];
      const { run, device, door, id } = await madeAndUnanswered(
        "edit-as-read-own-create-unanswered",
        later,
      );
      expect((await device.catchUp()).ok).toBe(true);
      const caught = await device.get(id);
      expect(caught.ok && caught.value.version).toBe(1);
      const read = { title: "made here", body: "mine" };
      // The witness: not said to be read, an edit on 0 is refused, because
      // the copy holds 1.
      const unsaid = await device.update(id, { properties: read, version: 0 });
      expect(unsaid.ok ? "queued" : unsaid.refusal.code).toBe("invalid");

      const queued = await device.update(id, {
        properties: read,
        version: 0,
        asRead: true,
      });
      expect(
        queued.ok,
        `an edit read from the new item while its create waited was refused: ${JSON.stringify(queued)}`,
      ).toBe(true);
      const report = await drained(device);

      expect(
        sentOn(run, `/items/${id}`),
        "the edit went out on a version other than the one its create made",
      ).toEqual([1]);
      expect(verdictsOf(report, "update_item", id)).toEqual(["accepted"]);
      expect(door.rows.get(id)?.properties).toEqual(read);
    });

    it("keeps both where another device changed the property an edit read at version 0 of its own create changed before the create was answered", async () => {
      const later: SseFrame[] = [];
      const { run, device, door, id } = await madeAndUnanswered(
        "edit-as-read-own-create-unanswered-collides",
        later,
      );
      elsewhere(door, id, { body: "theirs" });
      const { edges: _edges, ...atTwo } = door.wire(id);
      later.push(copyItemEvent("12", "item.updated", atTwo));
      expect((await device.catchUp()).ok).toBe(true);
      const caught = await device.get(id);
      expect(caught.ok && caught.value.version).toBe(2);

      const queued = await device.update(id, {
        properties: { body: "mine" },
        version: 0,
        asRead: true,
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      const report = await drained(device);

      expect(sentOn(run, `/items/${id}`)).toEqual([1]);
      expect(verdictsOf(report, "update_item", id)).toEqual(["conflicted"]);
      expect(
        door.rows.get(id)?.properties.body,
        "an edit read while its create waited was taken over the body another device wrote since",
      ).toBe("theirs");
      expect(
        copies(door),
        "the body the edit carried was not kept in a copy beside the item",
      ).toEqual(["mine"]);
    });

    it("queues an exact edit read at version 0 of its own unanswered create on the version that create made, which the server refuses once another device has changed the item", async () => {
      const later: SseFrame[] = [];
      const { run, device, door, id } = await madeAndUnanswered(
        "edit-as-read-own-create-unanswered-exact",
        later,
      );
      elsewhere(door, id, { body: "theirs" });
      const { edges: _edges, ...atTwo } = door.wire(id);
      later.push(copyItemEvent("12", "item.updated", atTwo));
      expect((await device.catchUp()).ok).toBe(true);
      const caught = await device.get(id);
      expect(caught.ok && caught.value.version).toBe(2);

      const queued = await device.update(id, {
        properties: { body: "mine" },
        version: 0,
        asRead: true,
        exact: true,
      });
      expect(
        queued.ok,
        `an exact edit read from the new item while its create waited was refused before it was queued: ${JSON.stringify(queued)}`,
      ).toBe(true);
      const report = await drained(device);

      const sent = run.server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.pathname === `/items/${id}`,
      );
      expect(
        sent.map((request) => {
          const body = JSON.parse(request.body) as Record<string, unknown>;
          return [body.version, body.version_match];
        }),
        "the exact edit did not go out on the version its create made with version_match exact",
      ).toEqual([[1, "exact"]]);
      const row = report.verdicts.find(
        (entry) => entry.kind === "update_item" && entry.item_id === id,
      );
      expect([row?.verdict, row?.reason]).toEqual([
        "refused",
        "version_conflict",
      ]);
      expect(
        door.rows.get(id)?.properties.body,
        "an exact edit read before its create was answered overwrote the body another device wrote since",
      ).toBe("theirs");
      expect(
        copies(door),
        "an exact edit that was refused left a copy of what it carried",
      ).toEqual([]);
    });
  });
});

/**
 * A create refused onto an item its natural key names that no read finds, with
 * a tag, an edit and an edge made to the create's item after the refusal, each
 * held for it. `readable` lets the next read find the item. With `pinned`, the
 * create's item is pinned before the create is sent.
 */
async function heldBehindUnfoundLanding(name: string, pinned = false) {
  const theirs = "01a00000-0000-7000-8000-0000000000cb";
  harness = await hydratedHarness(name, { items: held() });
  const { device, server } = harness;
  const created = await device.create({
    type: "core.note",
    properties: { title: "mine", body: "mine" },
    source: "notes",
    sourceId: "hidden.md",
    version: 0,
  });
  if (!created.ok) throw new Error(JSON.stringify(created));
  const local = created.value.item_id ?? "";
  const row = {
    id: theirs,
    version: 2,
    properties: { title: "theirs", body: "theirs" },
    tier: "library" as const,
    occurred_at: "2026-01-01T00:00:00.000Z",
    source_id: "hidden.md",
    type: "core.note",
  };
  let found = false;
  scriptWrites(server, {
    create: [answers.ancestorUnavailable(row, 0)],
    read: [
      () =>
        found
          ? answers.updated(
              wireItem({
                id: theirs,
                version: 2,
                properties: row.properties,
                source: "notes",
                source_id: "hidden.md",
              }),
            )
          : refusal(404, "item_not_found", "Item not found"),
    ],
    tags: [{ kind: "json", status: 200, body: {} }],
    edges: [edgeCreateDoor(server)],
  });
  if (pinned) {
    const pin = await device.pin(local);
    if (!pin.ok || !pin.value.pinned) throw new Error(JSON.stringify(pin));
  }
  const first = await device.drain();
  if (!first.ok) throw new Error(JSON.stringify(first));
  // Made after the refusal, against the item the copy still shows under the
  // id it minted.
  const tagged = await device.addTag(local, "later");
  const edited = await device.update(local, {
    properties: { title: "later" },
    version: 0,
  });
  const linked = await device.createEdge({
    source: HELD.id,
    target: local,
    type: "references",
  });
  if (!tagged.ok || !edited.ok || !linked.ok)
    throw new Error(JSON.stringify([tagged, edited, linked]));
  const second = await device.drain();
  if (!second.ok) throw new Error(JSON.stringify(second));
  expect(
    server.requests
      .filter(isWrite)
      .map((request) => `${request.method} ${request.pathname}`),
    "a write to the item a refused create made went to an id the server never held",
  ).toEqual(["POST /items"]);
  return {
    device,
    server,
    theirs,
    local,
    created: created.value,
    tagged: tagged.value,
    edited: edited.value,
    linked: linked.value,
    readable: () => {
      found = true;
    },
  };
}

function edgeCreateDoor(
  server: ScriptedServer,
): Extract<Responder, (...args: never[]) => unknown> {
  const rows = new Map<string, WireEdgeOptions>();
  server.copyAnswer("GET", /^\/edges\/[^/]+$/, (request) => {
    const row = rows.get(request.pathname.split("/").at(-1) ?? "");
    return row === undefined
      ? refusal(404, "edge_not_found", "No such edge")
      : writeAnswers.edge(row, 200);
  });
  return (request) => {
    const row = JSON.parse(request.body) as WireEdgeOptions;
    rows.set(row.id, row);
    return writeAnswers.edge(row);
  };
}

/** A create door with an independently readable current item map. */
function createDoor(
  server: ScriptedServer,
): Extract<Responder, (...args: never[]) => unknown> {
  const rows = new Map<string, ReturnType<typeof wireItem>>();
  server.copyAnswer("GET", /^\/items\/[^/]+$/, (request) => {
    const row = rows.get(request.pathname.split("/").at(-1) ?? "");
    return row === undefined
      ? refusal(404, "item_not_found", "No such item")
      : answers.updated(row);
  });
  return (request) => {
    const sent = JSON.parse(request.body);
    const row = wireItem({
      id: sent.id,
      type: sent.type,
      tier: sent.tier,
      properties: sent.properties,
    });
    rows.set(String(row.id), row);
    return answers.created(row);
  };
}

describe("drains that overlap", () => {
  it("refuses a drain from a second process while one runs, and sends each write once", async () => {
    harness = await hydratedHarness("queue-one-drain", { items: held() });
    const { device, server } = harness;
    for (const title of ["first", "second", "third"]) {
      expect(
        (
          await device.create({
            type: "core.note",
            properties: { title, body: title },
          })
        ).ok,
      ).toBe(true);
    }
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    const taking = createDoor(server);
    scriptWrites(server, {
      create: [
        (request) => ({ kind: "gated", until, then: taking(request) }),
        taking,
      ],
    });
    const creates = () =>
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ).length;
    const first = device.hold(["drain"]);
    try {
      await vi.waitFor(
        () => {
          expect(creates(), first.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const second = await device.drain();
      expect(
        second.ok,
        "a second drain ran beside the first, so both send every write still unanswered",
      ).toBe(false);
      if (!second.ok) expect(second.refusal.code).toBe("reading_handle");
      expect(creates(), "the second drain sent a write").toBe(1);
      release();
      await first.exited();
      expect(first.exitCode(), first.stderr).toBe(0);
    } finally {
      release();
      await first.stop();
    }
    expect(creates(), "a write was sent more than once").toBe(3);
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => row.verdict),
      "the first drain did not answer every write",
    ).toEqual(["accepted", "accepted", "accepted"]);
  });
});

describe("a create the slice does not hold", () => {
  const FEED = "01a00000-0000-7000-8000-0000000000f1";
  /** What the next catch-up's stream answers. */
  let stream: Answer = copyHeadRead("10");

  async function feedSlice(
    label: string,
    tier: SliceTier = "feed",
  ): Promise<Harness> {
    const started = await startHarness(label);
    scriptHydration(started.server, {
      head: "10",
      items: { "core.note": [{ item: { id: FEED, tier: "feed" } }] },
    });
    const hydrated = await started.device.hydrate(["core.note"], tier);
    expect(hydrated.ok, JSON.stringify(hydrated)).toBe(true);
    // The hydration's head read answers once more, then `stream` does.
    stream = copyHeadRead("10");
    started.server.copyAnswer("GET", "/events", () => stream);
    expect((await started.device.catchUp()).ok).toBe(true);
    return started;
  }

  it("sends a create naming no tier with the tier the slice holds", async () => {
    harness = await feedSlice("queue-create-slice-tier");
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "no tier named", body: "no tier named" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const shown = await device.get(created.value.item_id ?? "");
    expect(
      shown.ok && shown.value.tier,
      "a create naming no tier was shown at a tier the slice does not hold",
    ).toBe("feed");
    scriptWrites(server, { create: [createDoor(server)] });
    expect((await device.drain()).ok).toBe(true);
    const sent = server.requests.find(
      (request) => request.method === "POST" && request.pathname === "/items",
    );
    expect(
      (JSON.parse(sent?.body ?? "{}") as { tier?: string }).tier,
      "a create naming no tier went without one, so the server gave it the key's default tier and the copy let it go at its echo",
    ).toBe("feed");
  });

  it("sends a create naming no tier from a slice of both tiers at the library, and one naming the feed at the feed", async () => {
    harness = await feedSlice("queue-create-both-tiers", "all");
    const { device, server } = harness;
    const ids: Record<string, string> = {};
    for (const [label, tier] of [
      ["unnamed", undefined],
      ["feed", "feed"],
    ] as const) {
      const created = await device.create({
        type: "core.note",
        ...(tier === undefined ? {} : { tier }),
        properties: { title: label, body: label },
      });
      expect(created.ok, JSON.stringify(created)).toBe(true);
      ids[label] = created.ok ? (created.value.item_id ?? "") : "";
    }
    const shown = async (id: string) => {
      const read = await device.get(id);
      return read.ok ? read.value.tier : read;
    };
    expect(
      await shown(ids.unnamed!),
      "a create naming no tier in a slice of both was not shown at the library",
    ).toBe("library");
    expect(await shown(ids.feed!)).toBe("feed");
    const status = await device.status();
    expect(
      status.ok && status.value.pinned,
      "a create a slice of both holds was pinned as one it does not",
    ).toEqual([]);
    const door = createDoor(server);
    scriptWrites(server, { create: [door, door] });
    expect((await device.drain()).ok).toBe(true);
    const sent = server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      )
      .map((request) => (JSON.parse(request.body) as { tier?: string }).tier);
    expect(
      sent,
      "a create naming no tier went without one from a slice of both, so the server gave it the key's default tier",
    ).toEqual(["library", "feed"]);
  });

  it("holds a create the slice does not hold through its answer and its event", async () => {
    harness = await feedSlice("queue-create-outside-slice");
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      tier: "library",
      properties: { title: "another tier", body: "another tier" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const id = created.value.item_id ?? "";
    scriptWrites(server, { create: [createDoor(server)] });
    const drained = await device.drain();
    expect(drained.ok && drained.value.verdicts[0]?.verdict).toBe("accepted");
    const { edges: _edges, ...row } = wireItem({
      id,
      tier: "library",
      properties: { title: "another tier", body: "another tier" },
    });
    stream = copyReplay("11", [copyItemEvent("11", "item.created", row)]);
    expect((await device.catchUp()).ok).toBe(true);
    const held = await device.get(id);
    expect(
      held.ok && held.value.tier,
      "a create the copy showed as saved was let go at its own event, with nothing saying so",
    ).toBe("library");
    const status = await device.status();
    expect(status.ok && status.value.pinned).toContain(id);

    // The witness: an item of that tier another device made is not held.
    const other = "01a00000-0000-7000-8000-0000000000f2";
    const { edges: _theirs, ...theirs } = wireItem({
      id: other,
      tier: "library",
    });
    stream = copyReplay("12", [copyItemEvent("12", "item.created", theirs)]);
    expect((await device.catchUp()).ok).toBe(true);
    expect((await device.get(other)).ok).toBe(false);
  });

  it("pins a create of a type the slice does not take when it is queued", async () => {
    harness = await feedSlice("queue-create-outside-type");
    const { device } = harness;
    const created = await device.create({
      type: "core.event",
      tier: "feed",
      properties: { title: "another type" },
    });
    if (!created.ok) throw new Error(JSON.stringify(created));
    const status = await device.status();
    expect(
      status.ok && status.value.pinned,
      "a create of a type outside the slice was not pinned, so its own event would let it go",
    ).toContain(created.value.item_id);
    // The witness: a create the slice takes is not pinned.
    const inside = await device.create({
      type: "core.note",
      tier: "feed",
      properties: { title: "inside", body: "inside" },
    });
    if (!inside.ok) throw new Error(JSON.stringify(inside));
    const after = await device.status();
    expect(after.ok && after.value.pinned).not.toContain(inside.value.item_id);
  });

  /** Answers every create under the id it names, or one it mints, and every
   *  read of an item it made, which `rows` then holds. */
  function keyedCreateDoor(
    server: ScriptedServer,
    rows = new Map<string, ReturnType<typeof wireItem>>(),
  ) {
    let minted = 0;
    server.copyAnswer("GET", /^\/items\/[^/]+$/, (request) => {
      const row = rows.get(request.pathname.split("/").at(-1) ?? "");
      return row === undefined
        ? refusal(404, "item_not_found", "No such item")
        : answers.updated(row);
    });
    return (request: { body: string }) => {
      const sent = JSON.parse(request.body);
      minted += 1;
      const row = wireItem({
        id:
          sent.id ??
          `01a00000-0000-7000-8000-0000000001${String(minted).padStart(2, "0")}`,
        tier: sent.tier ?? "library",
        properties: sent.properties,
        source: sent.source,
        source_id: sent.source_id,
      });
      rows.set(String(row.id), row);
      return answers.created(row);
    };
  }

  /** Answers a lookup by natural key with the items `rows` holds under it. */
  function lookupDoor(rows: Map<string, ReturnType<typeof wireItem>>) {
    return (request: { body: string }) => {
      const asked = JSON.parse(request.body) as {
        source: string;
        source_ids: string[];
      };
      return answers.lookup(
        asked.source_ids.flatMap((key) =>
          [...rows.values()].filter(
            (row) => row.source === asked.source && row.source_id === key,
          ),
        ),
      );
    };
  }

  const lookups = (server: ScriptedServer) =>
    server.requests
      .filter(
        (request) =>
          request.method === "POST" && request.pathname === "/items/lookup",
      )
      .map((request) => JSON.parse(request.body) as unknown);

  const sentTiers = (server: ScriptedServer) =>
    server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      )
      .map((request) => {
        const body = JSON.parse(request.body) as { tier?: string };
        return "tier" in body ? body.tier : "none";
      });

  it("sends no tier with a create whose natural key names an item the copy holds, and shows it at that item's tier", async () => {
    const KEPT = "01a00000-0000-7000-8000-0000000000f6";
    harness = await startHarness("queue-keyed-create-no-tier");
    const { device, server } = harness;
    scriptHydration(server, {
      head: "10",
      items: {
        "core.note": [
          {
            item: {
              id: KEPT,
              tier: "feed",
              source: "notes",
              source_id: "kept.md",
              properties: { title: "kept", body: "kept" },
            },
          },
        ],
      },
    });
    expect((await device.hydrate(["core.note"], "all")).ok).toBe(true);
    const created = await device.create({
      type: "core.note",
      properties: { title: "re-saved", body: "kept" },
      source: "notes",
      sourceId: "kept.md",
    });
    if (!created.ok) throw new Error(JSON.stringify(created));
    const shown = await device.get(created.value.item_id ?? "");
    expect(shown.ok && shown.value.tier).toBe("feed");
    const door = keyedCreateDoor(server);
    scriptWrites(server, { create: [door] });
    expect((await device.drain()).ok).toBe(true);
    expect(
      sentTiers(server),
      "a create carrying the natural key of an item the copy holds named a tier, which would move that item",
    ).toEqual(["none"]);
  });

  it("sends a create naming no tier whose natural key names its own create still waiting at that create's tier", async () => {
    harness = await feedSlice("queue-keyed-create-own-tier");
    const { device, server } = harness;
    const first = await device.create({
      type: "core.note",
      tier: "library",
      properties: { title: "first", body: "first" },
      source: "notes",
      sourceId: "twice.md",
    });
    const again = await device.create({
      type: "core.note",
      properties: { title: "again", body: "again" },
      source: "notes",
      sourceId: "twice.md",
    });
    if (!first.ok || !again.ok) throw new Error(JSON.stringify([first, again]));
    const shown = await device.get(again.value.item_id ?? "");
    expect(
      shown.ok && shown.value.tier,
      "the second create was not shown at the tier of the create it follows",
    ).toBe("library");
    // The first is refused, so the second makes the item, and no item holds
    // the key when the device asks.
    const rows = new Map<string, ReturnType<typeof wireItem>>();
    const door = keyedCreateDoor(server, rows);
    scriptWrites(server, {
      create: [refusal(400, "validation_error", "Refused"), door],
      lookup: [lookupDoor(rows)],
    });
    expect((await device.drain()).ok).toBe(true);
    expect(
      lookups(server),
      "the create naming no tier went without asking whether an item holds its key",
    ).toEqual([
      { type: "core.note", source: "notes", source_ids: ["twice.md"] },
    ]);
    expect(
      sentTiers(server),
      "a create naming no tier whose key names a create still waiting went at another tier, so with the first refused it made the item at the key's default",
    ).toEqual(["library", "library"]);
  });

  it("asks the server about a create's natural key before it sends it, and sends no tier where an item holds the key", async () => {
    harness = await feedSlice("queue-keyed-create-lookup");
    const { device, server } = harness;
    // An item a person moved to the library, which a copy of the feed does
    // not hold.
    const rows = new Map<string, ReturnType<typeof wireItem>>();
    const moved = wireItem({
      id: "01a00000-0000-7000-8000-0000000000f7",
      tier: "library",
      source: "notes",
      source_id: "moved.md",
    });
    rows.set(String(moved.id), moved);
    const ids: string[] = [];
    for (const key of ["moved.md", "fresh.md"]) {
      const created = await device.create({
        type: "core.note",
        properties: { title: key, body: key },
        source: "notes",
        sourceId: key,
      });
      if (!created.ok) throw new Error(JSON.stringify(created));
      ids.push(created.value.item_id ?? "");
    }
    for (const id of ids) {
      const shown = await device.get(id);
      expect(
        shown.ok && shown.value.tier,
        "a create naming no tier was not shown at the slice's tier",
      ).toBe("feed");
    }
    const door = keyedCreateDoor(server, rows);
    scriptWrites(server, { create: [door, door], lookup: [lookupDoor(rows)] });
    const drained = await device.drain();
    expect(drained.ok && drained.value.answered, JSON.stringify(drained)).toBe(
      2,
    );
    expect(
      lookups(server),
      "the creates of one type and source were not asked about in one lookup",
    ).toEqual([
      {
        type: "core.note",
        source: "notes",
        source_ids: ["moved.md", "fresh.md"],
      },
    ]);
    expect(
      sentTiers(server),
      "a create whose key names an item the server holds named a tier, which moves that item, or a new key went without one and took the key's default",
    ).toEqual(["none", "feed"]);
  });

  /** Queues one keyed create naming no tier per key, under `source`, or
   *  naming none where it is `null`. */
  async function keyedCreates(
    device: Harness["device"],
    keys: string[],
    source: string | null = "notes",
  ): Promise<void> {
    for (const key of keys) {
      const created = await device.create({
        type: "core.note",
        properties: { title: key, body: key },
        ...(source === null ? {} : { source }),
        sourceId: key,
      });
      if (!created.ok) throw new Error(JSON.stringify(created));
    }
  }

  it("holds a create whose natural key the server cannot look up now, and sends it once a lookup answers", async () => {
    harness = await feedSlice("queue-keyed-create-lookup-fails");
    const { device, server } = harness;
    await keyedCreates(device, ["later.md"]);
    const rows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      create: [keyedCreateDoor(server, rows)],
      lookup: [refusal(503, "unavailable", "restarting"), lookupDoor(rows)],
    });
    const held = await device.drain();
    if (!held.ok) throw new Error(JSON.stringify(held));
    expect(held.value.unavailable).toContain("natural key");
    expect([held.value.answered, held.value.undelivered]).toEqual([0, 1]);
    expect(
      sentTiers(server),
      "a create went before the server said whether an item holds its key",
    ).toEqual([]);
    const queued = await device.queue();
    expect(
      queued.ok && queued.value.map((row) => [row.verdict, row.refusals]),
      "a lookup the server could not answer was counted against the create",
    ).toEqual([[null, 0]]);

    // The witness: answered, the same lookup sends it.
    const sent = await device.drain();
    expect(sent.ok && sent.value.answered).toBe(1);
    expect(sentTiers(server)).toEqual(["feed"]);
    expect(lookups(server)).toHaveLength(2);
  });

  it("sends a create with no tier where a lookup cannot say whether an item holds its key", async () => {
    for (const [why, answer] of [
      ["403", answers.forbidden("type_not_permitted")],
      ["404", refusal(404, "not_found", "No such door")],
      ["400 unknown_type", refusal(400, "unknown_type", "No such type")],
      ["405", refusal(405, "method_not_allowed", "Not here")],
    ] as const) {
      harness = await feedSlice(
        `queue-keyed-create-lookup-${why.split(" ")[0]}`,
      );
      const { device, server } = harness;
      await keyedCreates(device, ["unsaid.md"]);
      scriptWrites(server, {
        create: [keyedCreateDoor(server)],
        lookup: [answer],
      });
      const drained = await device.drain();
      expect(drained.ok && drained.value.answered, why).toBe(1);
      expect(
        sentTiers(server),
        `a lookup refused ${why} sent the slice's tier, which moves an item a person placed`,
      ).toEqual(["none"]);
      await harness.stop();
      harness = undefined;
    }
  });

  it("asks again in halves when a lookup of several keys is refused, and sends a key refused alone with no tier", async () => {
    harness = await feedSlice("queue-keyed-create-lookup-halves");
    const { device, server } = harness;
    await keyedCreates(device, ["a.md", "refused.md", "c.md"]);
    const rows = new Map<string, ReturnType<typeof wireItem>>();
    const door = keyedCreateDoor(server, rows);
    scriptWrites(server, {
      create: [door, door, door],
      lookup: [
        refusal(413, "request_too_large", "Too large"),
        lookupDoor(rows),
        refusal(400, "validation_error", "Refused"),
        refusal(400, "validation_error", "Refused"),
        lookupDoor(rows),
      ],
    });
    const drained = await device.drain();
    expect(drained.ok && drained.value.answered).toBe(3);
    expect(
      lookups(server).map(
        (body) => (body as { source_ids: string[] }).source_ids,
      ),
      "a lookup refused for its size, or for one key, was not asked again in halves",
    ).toEqual([
      ["a.md", "refused.md", "c.md"],
      ["a.md"],
      ["refused.md", "c.md"],
      ["refused.md"],
      ["c.md"],
    ]);
    expect(
      sentTiers(server),
      "one key the lookup refused decided the tier of the keys asked beside it",
    ).toEqual(["feed", "none", "feed"]);
  });

  it("parks the queue when the lookup of a create's natural key refuses the credential", async () => {
    harness = await feedSlice("queue-keyed-create-lookup-401");
    const { device, server } = harness;
    await keyedCreates(device, ["refused-key.md"]);
    scriptWrites(server, {
      create: [keyedCreateDoor(server)],
      lookup: [answers.unauthorized()],
    });
    const drained = await device.drain();
    if (!drained.ok) throw new Error(JSON.stringify(drained));
    expect(drained.value.stopped).toContain("credential");
    expect(
      sentTiers(server),
      "a create went after its lookup was refused the credential",
    ).toEqual([]);
    const queued = await device.queue();
    expect(
      queued.ok && queued.value.map((row) => [row.verdict, row.reason]),
    ).toEqual([["blocked", "credential_refused"]]);
  });

  it("looks a create naming no source up under its credential's own, and sends it with no tier where that cannot be learned", async () => {
    harness = await feedSlice("queue-keyed-create-own-source");
    const { device, server } = harness;
    await keyedCreates(device, ["own.md"], null);
    const rows = new Map<string, ReturnType<typeof wireItem>>();
    scriptWrites(server, {
      create: [keyedCreateDoor(server, rows)],
      lookup: [lookupDoor(rows)],
    });
    expect((await device.drain()).ok).toBe(true);
    expect(
      lookups(server),
      "a create naming no source was not looked up under the source the server stamps it with",
    ).toEqual([
      { type: "core.note", source: SERVED_SOURCE, source_ids: ["own.md"] },
    ]);
    expect(sentTiers(server)).toEqual(["feed"]);

    // A signed-in app's token: the door that names the source refuses it.
    const app = await startHarness("queue-keyed-create-no-source");
    try {
      scriptHydration(app.server, {
        head: "10",
        key: [answers.forbidden("forbidden")],
      });
      expect((await app.device.hydrate(["core.note"], "feed")).ok).toBe(true);
      await keyedCreates(app.device, ["app.md"], null);
      scriptWrites(app.server, { create: [keyedCreateDoor(app.server)] });
      expect((await app.device.drain()).ok).toBe(true);
      expect(lookups(app.server)).toEqual([]);
      expect(
        sentTiers(app.server),
        "a create whose source could not be learned went at the slice's tier, which moves an item a person placed",
      ).toEqual(["none"]);
    } finally {
      await app.stop();
    }
  });

  it("moves the pin of a create the slice does not hold onto the item a refusal names its natural key under", async () => {
    harness = await feedSlice("queue-landed-pin");
    const { device, server } = harness;
    const THEIRS = "01a00000-0000-7000-8000-0000000000f3";
    const created = await device.create({
      type: "core.note",
      tier: "library",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "pinned.md",
      version: 0,
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const before = await device.status();
    expect(
      before.ok && before.value.pinned,
      "the create outside the slice was not pinned, so nothing below is about its pin",
    ).toContain(local);
    const theirs = {
      id: THEIRS,
      version: 1,
      properties: { title: "theirs", body: "theirs" },
      tier: "library" as const,
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: "pinned.md",
      type: "core.note",
    };
    scriptWrites(server, {
      create: [answers.ancestorUnavailable(theirs, 0)],
      read: [
        answers.updated(
          wireItem({
            id: THEIRS,
            version: 1,
            tier: "library",
            properties: theirs.properties,
            source: "notes",
            source_id: "pinned.md",
          }),
        ),
      ],
    });
    const drained = await device.drain();
    expect(drained.ok && drained.value.verdicts[0]?.verdict).toBe("refused");
    const status = await device.status();
    expect(
      status.ok && status.value.pinned,
      "the pin stayed on the id the device minted, so the item the create landed on is let go at its next event",
    ).toEqual(expect.arrayContaining([THEIRS]));
    expect(status.ok && status.value.pinned).not.toContain(local);
    const held = await device.get(THEIRS);
    expect(held.ok && held.value.tier).toBe("library");
  });
});
