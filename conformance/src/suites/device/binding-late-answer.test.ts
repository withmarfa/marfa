import { v7 as uuidv7 } from "uuid";
import { describe, it, expect, afterEach, vi } from "vitest";
import { scriptWrites, type BindingHarness } from "./harness.js";
import {
  HELD,
  bindingHarness,
  createsSent,
  heldBy,
  queueNotes,
  servedBy,
  takeCreates,
  untilHeld,
  untilOpen,
  untilReached,
} from "./binding.shared.js";
import {
  answers,
  copyHeadRead,
  copyItemEvent,
  copyReplay,
  edgeEvent,
  typeCatalog,
  wireEdge,
  wireItem,
  wireType,
} from "../../device/marfa-answers.js";
import {
  BUILT_FOR,
  StreamFeed,
  type Answer,
} from "../../device/scripted-server.js";

/** The command holds the copy for a call's whole run; a binding runs the next call while the first waits on the server, which is where an answer comes late. */

let harness: BindingHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

describe("an answer that comes late", () => {
  it("lets a late answer neither expire nor change a copy a hydration has begun to replace since the request was made", async () => {
    const instance = { now: "instance-before" };
    const followed = await bindingHarness("binding-late-answer", {
      instance: () => instance.now,
    });
    harness = followed;
    const { server, device, events } = followed;
    const before = await device.status();
    expect(before.ok && before.value.instanceId).toBe("instance-before");
    await queueNotes(device, "waiting");
    takeCreates(server);

    // A drain asks the root which instance it is writing to before it sends.
    // The answer is held, and says what the root said before the server was
    // replaced.
    let lateRoot: () => void = () => {};
    const answered = new Promise<void>((resolve) => {
      lateRoot = resolve;
    });
    let asked = 0;
    server.answer("GET", "/", () => {
      asked += 1;
      return asked === 1
        ? {
            kind: "gated",
            until: answered,
            then: answers.root(Number(BUILT_FOR), "instance-before"),
          }
        : answers.root(Number(BUILT_FOR), instance.now);
    });

    const drain = device.drain();
    await vi.waitFor(() => {
      expect(asked, "the drain did not ask which instance it is").toBe(1);
    });

    instance.now = "instance-after";
    events.set(
      servedBy("instance-after", copyHeadRead("10")),
      servedBy("instance-after", copyReplay("10", [])),
      HELD,
    );
    await device.hooks.hold("hydration-replacing");
    const hydration = device.hydrate(["core.note"], "library");
    await untilHeld(device, "hydration-replacing");
    const replacing = await device.status();
    expect(
      replacing.ok && [replacing.value.hydration, replacing.value.instanceId],
      "the hydration had not begun to replace the copy",
    ).toEqual(["in_progress", "instance-after"]);

    lateRoot();
    const late = await drain;
    expect(
      late.ok ? "ended" : late.refusal.code,
      "a drain whose answer came after the copy was replaced went on, or expired the copy",
    ).not.toBe("copy_expired");
    expect(
      createsSent(server),
      "a write was sent on the strength of an answer about a copy that is gone",
    ).toEqual([]);
    const during = await device.status();
    expect(
      during.ok && [during.value.hydration, during.value.instanceId],
      "the late answer changed the copy being built",
    ).toEqual(["in_progress", "instance-after"]);

    await device.hooks.release("hydration-replacing");
    const built = await hydration;
    expect(
      built.ok ? "built" : built.refusal.code,
      "the late answer expired the copy the hydration was building",
    ).toBe("built");
    const after = await device.status();
    expect(after.ok && [after.value.hydration, after.value.instanceId]).toEqual(
      ["complete", "instance-after"],
    );
  });
});

describe("the answer to a write sent before a refill began", () => {
  it("records an answer that arrives once a refill of a current copy has begun, and holds the write in the filled copy", async () => {
    const followed = await bindingHarness("binding-refill-late-answer");
    harness = followed;
    const { server, device, events } = followed;
    const [queued, later] = await queueNotes(device, "in flight", "behind it");
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    takeCreates(server, (take) => [
      (request) => ({ kind: "gated", until: gate, then: take(request) }),
    ]);
    const drain = device.drain();
    await vi.waitFor(() => {
      expect(createsSent(server)).toEqual([queued]);
    });

    events.set(copyHeadRead("10"), copyReplay("10", []));
    await device.hooks.hold("hydration-replacing");
    const refill = device.refill();
    await untilHeld(device, "hydration-replacing");
    const filling = await device.status();
    expect(
      filling.ok && filling.value.hydration,
      "the refill had not begun, so nothing below is about an answer after it",
    ).toBe("stale");
    release();
    await drain;
    await device.hooks.release("hydration-replacing");
    const filled = await refill;
    expect(filled.ok, JSON.stringify(filled)).toBe(true);

    const next = await device.drain();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => [row.itemId, row.verdict]),
      "an answer that came after the refill began was lost",
    ).toEqual([
      [queued, { verdict: "accepted" }],
      [later, { verdict: "accepted" }],
    ]);
    expect(createsSent(server), "a write was sent twice").toEqual([
      queued,
      later,
    ]);
    for (const id of [queued, later]) {
      const held = await device.get(id ?? "");
      expect(held.ok && held.value?.version, JSON.stringify(held)).toBe(1);
    }
  });
});

describe("the answer to a write a stopped drain left in flight", () => {
  it("records no answer to a write a stopped drain left in flight when it arrives after the drain has ended, and records the server's answer once the next drain sends the write again under its key", async () => {
    const followed = await bindingHarness("binding-stop-late-answer");
    harness = followed;
    const { server, device } = followed;
    const [queued] = await queueNotes(device, "in flight");
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    takeCreates(server, (take) => [
      (request) => ({ kind: "gated", until: gate, then: take(request) }),
    ]);

    const stop = await device.newStop();
    const drain = device.drain(stop);
    await vi.waitFor(() => {
      expect(createsSent(server)).toEqual([queued]);
    });
    await stop.raise();
    const stopped = await drain;
    expect(
      stopped.ok ? "ended" : stopped.refusal.code,
      "a stopped drain waited on the write it had in flight",
    ).toBe("canceled");

    release();
    await untilReached(device, "answer-dropped");
    const left = await device.queue();
    expect(
      left.ok &&
        left.value.map((row) => [row.verdict, row.answer, row.refusals]),
      "the answer to a write a stopped drain had in flight was recorded after the drain ended",
    ).toEqual([[undefined, undefined, 0]]);

    // The witness: the next drain sends it again, under the key it had, and
    // records the answer.
    const next = await device.drain();
    expect(next.ok && next.value.answered, JSON.stringify(next)).toBe(1);
    const sent = server.requests.filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    );
    expect(sent.map((request) => request.headers["idempotency-key"])).toEqual([
      sent[0]?.headers["idempotency-key"],
      sent[0]?.headers["idempotency-key"],
    ]);
    expect(sent[0]?.headers["idempotency-key"]).toBeTruthy();
    const queue = await device.queue();
    expect(queue.ok && queue.value.map((row) => row.verdict)).toEqual([
      { verdict: "accepted" },
    ]);
  });
});

describe("a read that comes late", () => {
  it("brings back no item an event let go while the read after an answer was made", async () => {
    const [id, title] = ["moved-away", "edited here"];
    const feed = new StreamFeed();
    const followed = await bindingHarness("binding-late-read", {
      items: { "core.note": [{ item: { id, version: 1 } }] },
      catalog: typeCatalog([wireType("acme.task")]),
      streams: [heldBy(feed)],
    });
    harness = followed;
    const { server, device } = followed;
    const at = (version: number, type = "core.note") =>
      wireItem({ id, type, version, properties: { title } });
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let asked = 0;
    scriptWrites(server, {
      update: [answers.updated(at(2))],
      read: [
        () => {
          asked += 1;
          return { kind: "gated", until: gate, then: answers.updated(at(2)) };
        },
      ],
    });
    const holds = async () => {
      const read = await device.get(id);
      expect(read.ok, JSON.stringify(read)).toBe(true);
      return read.ok && read.value !== null;
    };

    const follow = await device.follow();
    await untilOpen(feed);
    const edited = await device.updateItem(id, {
      properties: { title },
      baseVersion: 1,
    });
    expect(edited.ok, JSON.stringify(edited)).toBe(true);
    const drain = device.drain();
    await vi.waitFor(() => {
      expect(asked, "the drain did not read the item back").toBe(1);
    });
    expect(await holds()).toBe(true);
    // Another client's change of type, made after the server answered the read.
    feed.push(copyItemEvent("11", "item.updated", at(3, "acme.task")));
    await vi.waitFor(
      async () => {
        expect(await holds(), "the event did not let the item go").toBe(false);
      },
      { timeout: 10_000, interval: 20 },
    );

    release();
    const drained = await drain;
    expect(
      drained.ok && drained.value.verdicts,
      JSON.stringify(drained),
    ).toHaveLength(1);
    expect(await holds(), "the late read put the item back").toBe(false);
    await follow.stop();
  });

  it("brings back no item an event let go while the read after its create was made", async () => {
    const [id, target, title] = [uuidv7(), uuidv7(), "made here"];
    const feed = new StreamFeed();
    const followed = await bindingHarness("binding-late-create", {
      items: { "core.note": [{ item: { id: target, version: 1 } }] },
      catalog: typeCatalog([wireType("acme.task")]),
      streams: [heldBy(feed)],
    });
    harness = followed;
    const { server, device } = followed;
    const at = (version: number, type = "core.note") =>
      wireItem({ id, type, version, properties: { title } });
    const edge = wireEdge({ id: "drawn", from_id: id, to_id: target });
    const edges = { references: { data: [edge], next_cursor: null } };
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let asked = 0;
    scriptWrites(server, {
      create: [answers.created({ ...at(1), edges })],
      read: [
        () => {
          asked += 1;
          return { kind: "gated", until: gate, then: answers.updated(at(1)) };
        },
      ],
    });
    const holds = async () => {
      const read = await device.get(id);
      expect(read.ok, JSON.stringify(read)).toBe(true);
      return read.ok && read.value !== null;
    };

    const follow = await device.follow();
    await untilOpen(feed);
    const made = await device.createItem({
      id,
      type: "core.note",
      properties: { title },
      edges: { references: [target] },
    });
    expect(made.ok, JSON.stringify(made)).toBe(true);
    const drain = device.drain();
    await vi.waitFor(() => {
      expect(asked, "the drain did not read the item back").toBe(1);
    });
    expect(await holds()).toBe(true);
    const shown = await device.status();
    expect(shown.ok && shown.value.edges, JSON.stringify(shown)).toBe(1);
    // Another client's change of type, made after the server answered the read.
    feed.push(copyItemEvent("11", "item.created", at(1)));
    feed.push(copyItemEvent("12", "item.updated", at(2, "acme.task")));
    await vi.waitFor(
      async () => {
        expect(await holds(), "the event did not let the item go").toBe(false);
      },
      { timeout: 10_000, interval: 20 },
    );

    release();
    const drained = await drain;
    expect(
      drained.ok && drained.value.verdicts,
      JSON.stringify(drained),
    ).toHaveLength(1);
    expect(await holds(), "the late read put the item back").toBe(false);
    const left = await device.status();
    expect(left.ok && left.value.edges, JSON.stringify(left)).toBe(0);
    await follow.stop();
  });
});

describe("a read or an answer that gives an edge late", () => {
  const to = uuidv7();
  const drawn = (id: string, from: string, version = 1) =>
    wireEdge({
      id,
      from_id: from,
      to_id: to,
      edge_type: "parent-of",
      version,
    });
  const blocks = (...edges: Record<string, unknown>[]) => ({
    "parent-of": { data: edges, next_cursor: null },
  });

  async function followed(
    label: string,
    notes: { id: string; edges?: Record<string, unknown> }[],
  ) {
    const feed = new StreamFeed();
    const started = await bindingHarness(label, {
      items: { "core.note": notes.map((item) => ({ item })) },
      streams: [heldBy(feed)],
    });
    harness = started;
    const { server, device } = started;
    const late = { asked: 0, release: () => {} };
    const gate = new Promise<void>((resolve) => {
      late.release = resolve;
    });
    /** Answers with what the server held when it was asked, once released. */
    const held = (then: Answer) => () => {
      late.asked += 1;
      return { kind: "gated" as const, until: gate, then };
    };
    const asked = () =>
      vi.waitFor(() => {
        expect(late.asked, "nothing asked for what is held").toBe(1);
      });
    const from = async (id: string) => {
      const read = await device.edgesFrom(id);
      expect(read.ok, JSON.stringify(read)).toBe(true);
      return read.ok ? read.value.map((edge) => edge.id) : [];
    };
    const until = (id: string, edges: string[]) =>
      vi.waitFor(async () => expect(await from(id)).toEqual(edges), {
        timeout: 10_000,
        interval: 20,
      });
    const follow = await device.follow();
    await untilOpen(feed);
    return { server, device, feed, follow, late, held, asked, from, until };
  }

  it("brings back no edge an event moved away while the read after an edit of it was made", async () => {
    const world = await followed("binding-late-edge-read", [
      { id: "first", edges: blocks(drawn("drawn", "first")) },
      { id: to },
    ]);
    const { server, device, feed, late } = world;
    const answer: Answer = {
      kind: "json",
      status: 200,
      body: { edge: drawn("drawn", "first", 2) },
    };
    scriptWrites(server, { edges: [answer] });
    server.copyAnswer("GET", /^\/edges\/[^/]+$/, world.held(answer));

    const edit = { properties: { note: "mine" }, baseVersion: 1 };
    expect(await device.updateEdge("drawn", edit)).toMatchObject({ ok: true });
    const drain = device.drain();
    await world.asked();
    expect(await world.from("first")).toEqual(["drawn"]);
    feed.push(edgeEvent("11", "edge.updated", drawn("drawn", "outside", 3)));
    await world.until("first", []);

    late.release();
    expect(await drain).toMatchObject({ ok: true });
    expect(await world.from("first")).toEqual([]);
    await world.follow.stop();
  });

  it("brings back no edge an event deleted while the answer to the create that drew it was on its way", async () => {
    const world = await followed("binding-late-edge-answer", [{ id: to }]);
    const { server, device, feed, late } = world;
    const id = uuidv7();
    const made = wireItem({ id });
    const edges = blocks(drawn("drawn", id));
    scriptWrites(server, {
      create: [world.held(answers.created({ ...made, edges }))],
      read: [answers.updated(made)],
    });

    const draft = {
      id,
      type: "core.note",
      properties: { title: id },
      edges: { "parent-of": [to] },
    };
    expect(await device.createItem(draft)).toMatchObject({ ok: true });
    const drain = device.drain();
    await world.asked();
    feed.push(copyItemEvent("11", "item.created", made));
    feed.push(edgeEvent("12", "edge.created", drawn("drawn", id)));
    await world.until(id, ["drawn"]);
    feed.push(edgeEvent("13", "edge.deleted", drawn("drawn", id)));
    await world.until(id, []);

    late.release();
    expect(await drain).toMatchObject({ ok: true });
    expect(await world.from(id)).toEqual([]);
    await world.follow.stop();
  });

  it("brings in no edge an event moved away while the pin of its from item was read, and holds one moved to it", async () => {
    const world = await followed("binding-late-edge-pin", [
      { id: "first", edges: blocks(drawn("moved here", "first")) },
      { id: to },
    ]);
    const { server, device, feed, late } = world;
    const edges = blocks(
      drawn("moved away", "pinned"),
      drawn("kept", "pinned"),
    );
    const pinned = wireItem({ id: "pinned", tier: "feed", edges });
    scriptWrites(server, { read: [world.held(answers.updated(pinned))] });

    const pin = device.pin("pinned");
    await world.asked();
    feed.push(
      edgeEvent("11", "edge.updated", drawn("moved away", "outside", 2)),
    );
    feed.push(
      edgeEvent("12", "edge.updated", drawn("moved here", "pinned", 2)),
    );
    await world.until("first", []);

    late.release();
    expect(await pin).toMatchObject({ ok: true });
    expect((await world.from("pinned")).sort()).toEqual(["kept", "moved here"]);
    await world.follow.stop();
  });

  it("holds no edge an event moved to an item whose pin then failed", async () => {
    const world = await followed("binding-pin-failed", [
      { id: "first", edges: blocks(drawn("moved here", "first")) },
      { id: to },
    ]);
    const { server, device, feed, late } = world;
    const gone: Answer = {
      kind: "json",
      status: 503,
      body: { error: { code: "unavailable", message: "busy" } },
    };
    scriptWrites(server, { read: [world.held(gone)] });
    const pin = device.pin("pinned");
    await world.asked();
    feed.push(
      edgeEvent("11", "edge.updated", drawn("moved here", "pinned", 2)),
    );
    await world.until("first", []);
    late.release();
    const ended = await pin;
    expect(ended.ok).toBe(false);
    expect(await world.from("pinned")).toEqual([]);
    await world.follow.stop();
  });

  it("brings back no edge the device's own move took away while the pin of its from item was read", async () => {
    const world = await followed("binding-pin-own-move", [
      { id: "first", edges: blocks(drawn("drawn", "first")) },
      { id: to },
    ]);
    const { server, device, feed, late } = world;
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let sent = 0;
    const moved: Answer = {
      kind: "json",
      status: 200,
      body: { edge: drawn("drawn", "outside", 2) },
    };
    scriptWrites(server, {
      edges: [
        () => {
          sent += 1;
          return { kind: "gated" as const, until: gate, then: moved };
        },
      ],
      read: [
        world.held(
          answers.updated(
            wireItem({ id: "first", edges: blocks(drawn("drawn", "first")) }),
          ),
        ),
      ],
    });
    server.copyAnswer("GET", /^\/edges\/[^/]+$/, moved);
    const pin = device.pin("first");
    await world.asked();
    await device.updateEdge("drawn", {
      properties: {},
      baseVersion: 1,
      moves: { end: "from", to: "outside" },
    });
    const drain = device.drain();
    await vi.waitFor(() => expect(sent).toBe(1));
    feed.push(edgeEvent("11", "edge.updated", drawn("drawn", "outside", 2)));
    await vi.waitFor(async () => {
      const status = await device.status();
      expect(JSON.stringify(status)).toContain('"11"');
    });
    release();
    expect(await drain).toMatchObject({ ok: true });
    expect(await world.from("first")).toEqual([]);
    late.release();
    expect(await pin).toMatchObject({ ok: true });
    expect(await world.from("first")).toEqual([]);
    await world.follow.stop();
  });

  it("holds an edge the device's own move took to an item whose pin was being read", async () => {
    const world = await followed("binding-pin-own-move-in2", [
      { id: "first", edges: blocks(drawn("drawn", "first")) },
      { id: to },
    ]);
    const { server, device, feed, late } = world;
    let release: () => void = () => {};
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let sent = 0;
    const moved: Answer = {
      kind: "json",
      status: 200,
      body: { edge: drawn("drawn", "pinned", 2) },
    };
    scriptWrites(server, {
      edges: [
        () => {
          sent += 1;
          return { kind: "gated" as const, until: gate, then: moved };
        },
      ],
      read: [
        world.held(answers.updated(wireItem({ id: "pinned", tier: "feed" }))),
      ],
    });
    server.copyAnswer("GET", /^\/edges\/[^/]+$/, moved);
    const pin = device.pin("pinned");
    await world.asked();
    await device.updateEdge("drawn", {
      properties: {},
      baseVersion: 1,
      moves: { end: "from", to: "pinned" },
    });
    const drain = device.drain();
    await vi.waitFor(() => expect(sent).toBe(1));
    feed.push(edgeEvent("11", "edge.updated", drawn("drawn", "pinned", 2)));
    await vi.waitFor(async () => {
      const status = await device.status();
      expect(JSON.stringify(status)).toContain('"11"');
    });
    release();
    expect(await drain).toMatchObject({ ok: true });
    late.release();
    expect(await pin).toMatchObject({ ok: true });
    expect(await world.from("pinned")).toEqual(["drawn"]);
    await world.follow.stop();
  });

  it("holds no item outside the slice an event brought while its pin was read and then failed", async () => {
    const world = await followed("binding-pin-failed-item", [{ id: to }]);
    const { server, device, feed, late } = world;
    const at = (version: number) =>
      wireItem({ id: "pinned", tier: "feed", version });
    const failed: Answer = {
      kind: "json",
      status: 503,
      body: { error: { code: "unavailable", message: "busy" } },
    };
    scriptWrites(server, {
      read: [world.held(failed), answers.updated(at(2))],
    });
    const holds = async () => {
      const read = await device.get("pinned");
      expect(read.ok, JSON.stringify(read)).toBe(true);
      return read.ok && read.value !== null;
    };
    const pin = device.pin("pinned");
    await world.asked();
    feed.push(copyItemEvent("11", "item.updated", at(2)));
    await vi.waitFor(async () => expect(await holds()).toBe(true), {
      timeout: 10_000,
      interval: 20,
    });
    late.release();
    expect((await pin).ok).toBe(false);
    expect(await holds()).toBe(false);
    await world.follow.stop();
  });
});
