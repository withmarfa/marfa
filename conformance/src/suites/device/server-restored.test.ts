import { afterEach, describe, expect, it } from "vitest";
import {
  answers,
  connected,
  copyItemEvent,
  copyReplay,
  copyStreamCursor,
  copyStreamLive,
  refusal,
  scriptedFingerprint,
  wireItem,
  withMetadata,
} from "../../device/marfa-answers.js";
import type { Answer, SseFrame } from "../../device/scripted-server.js";
import {
  scriptHydration,
  scriptWrites,
  startHarness,
  withoutLastEventFingerprint,
  type Harness,
} from "./harness.js";

let harness: Harness | undefined;
afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

async function tookEleven(label: string, next: () => Answer): Promise<Harness> {
  harness = await startHarness(label);
  const h = harness;
  scriptHydration(h.server, { head: "10" });
  h.server.copyAnswer(
    "GET",
    "/events",
    copyReplay("11", [
      copyItemEvent("11", "item.created", wireItem({ id: "n1" })),
    ]),
    () => next(),
  );
  expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
  const first = await h.device.catchUp();
  expect(first.ok, JSON.stringify(first)).toBe(true);
  expect(first.ok && first.value.applied).toBe(1);
  return h;
}

describe("a resume that names the last event the copy took", () => {
  it("asks the stream from the last event it took, naming that event's fingerprint", async () => {
    const h = await tookEleven("resume-fingerprint", () =>
      copyReplay("11", []),
    );
    const again = await h.device.catchUp();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    const asked = h.server.requests.filter(
      (request) => request.pathname === "/events",
    );
    expect(
      asked.map((request) => [
        request.headers["last-event-id"] ?? "(none)",
        request.headers["x-marfa-cursor-fingerprint"],
      ]),
      "a stream was not asked from the copy's cursor with the fingerprint of the event at it",
    ).toEqual([
      ["(none)", "none"],
      ["10", scriptedFingerprint("10")],
      ["10", scriptedFingerprint("10")],
      ["11", scriptedFingerprint("11")],
    ]);
    expect(again.ok && [again.value.applied, again.value.cursor]).toEqual([
      0,
      "11",
    ]);
  });

  // A proxy that drops `X-Marfa-Cursor-Fingerprint` leaves a server that compares nothing.
  function unchecked(): Answer {
    const marker = copyStreamCursor("11");
    return {
      kind: "sse",
      frames: [
        connected,
        {
          ...marker,
          data: {
            ...(marker.data as Record<string, unknown>),
            cursor_fingerprint: scriptedFingerprint("11"),
          },
        },
        copyItemEvent("12", "item.created", wireItem({ id: "n2" })),
      ],
    };
  }

  async function kept(h: Harness): Promise<void> {
    const status = await h.device.status();
    expect(
      status.ok && [status.value.hydration, status.value.event_cursor],
      "a resume the server did not compare expired the copy or took what followed",
    ).toEqual(["complete", "11"]);
    expect((await h.device.get("n2")).ok).toBe(false);
  }

  it("ends the catch-up and keeps the copy where the stream does not say it compared the fingerprint", async () => {
    const h = await tookEleven("resume-unchecked", unchecked);
    const again = await h.device.catchUp();
    expect(
      again.ok ? "caught up" : again.refusal.code,
      "a resume the server did not say it compared was read as the same log",
    ).toBe("stream_incomplete");
    await kept(h);
  });

  it("ends the held stream and keeps the copy where the stream does not say it compared the fingerprint", async () => {
    const h = await tookEleven("resume-unchecked-held", unchecked);
    const followed = await h.device.follow(3);
    expect(
      followed.ok ? "followed" : followed.refusal.code,
      "a held stream the server did not say it compared was read as the same log",
    ).toBe("stream_incomplete");
    await kept(h);
  });

  it("ends the catch-up and keeps the copy where a marker carries no cursor_fingerprint", async () => {
    // The shape a server sends to a request that reached it without `X-Marfa-Cursor-Fingerprint`.
    const bare = (marker: SseFrame): SseFrame => ({
      raw: `event: ${marker.event ?? ""}\ndata: ${JSON.stringify(marker.data)}\n\n`,
    });
    const h = await tookEleven("marker-unfingerprinted", () => ({
      kind: "sse",
      frames: [
        connected,
        bare(copyStreamCursor("12")),
        copyItemEvent("12", "item.created", wireItem({ id: "n2" })),
        bare(copyStreamLive("12")),
      ],
    }));
    const again = await h.device.catchUp();
    expect(
      again.ok ? "caught up" : again.refusal.code,
      "a stream whose markers say the header never reached the server was taken",
    ).toBe("stream_incomplete");
    await kept(h);
  });

  it("asks the stream from the event before the last one it took, naming no fingerprint, where the copy holds none for its cursor", async () => {
    const h = await tookEleven("resume-before-last", () =>
      copyReplay("11", [
        copyItemEvent("11", "item.created", wireItem({ id: "n1" })),
      ]),
    );
    withoutLastEventFingerprint(h.device.store);
    const again = await h.device.catchUp();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    const asked = h.server.requests.filter(
      (request) => request.pathname === "/events",
    );
    expect(
      [
        asked.at(-1)?.headers["last-event-id"],
        asked.at(-1)?.headers["x-marfa-cursor-fingerprint"],
      ],
      "a copy with no fingerprint for its cursor did not ask from the event before the last one it took",
    ).toEqual(["10", "none"]);
    expect(
      again.ok && [again.value.applied, again.value.cursor],
      "the event the copy took already was applied again",
    ).toEqual([0, "11"]);
  });

  it("expires the copy where the server holds another event at its cursor", async () => {
    const h = await tookEleven("resume-log-went-back", () =>
      refusal(409, "log_went_back", "another event", { head: "11" }),
    );
    const again = await h.device.catchUp();
    expect(
      again.ok ? "caught up" : again.refusal.code,
      "a log that holds another event at the copy's cursor was read as the same log",
    ).toBe("copy_expired");
  });
});

describe("a stream that carries an event at the cursor of a copy that took none", () => {
  it("applies no event at or before the cursor of a copy filled since it last took one", async () => {
    harness = await startHarness("restored-no-anchor");
    const h = harness;
    scriptHydration(h.server, { head: "10" });
    h.server.copyAnswer(
      "GET",
      "/events",
      copyReplay("11", [
        copyItemEvent("10", "item.created", wireItem({ id: "n0" })),
        copyItemEvent("11", "item.created", wireItem({ id: "n1" })),
      ]),
    );
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const caught = await h.device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    // The witness: the event after the cursor is applied.
    expect((await h.device.get("n1")).ok).toBe(true);
    expect(
      caught.ok && caught.value.applied,
      "an event at the cursor was applied",
    ).toBe(1);
    expect((await h.device.get("n0")).ok).toBe(false);
  });
});

describe("a write the server answered and no longer holds", () => {
  function held(id: string): Answer {
    return {
      kind: "json",
      status: 200,
      body: withMetadata(
        wireItem({ id, version: 1, properties: { title: "kept" } }),
      ),
    };
  }

  async function drainedCreate(
    label: string,
    read: (id: string) => Answer,
  ): Promise<Harness> {
    harness = await startHarness(label);
    const h = harness;
    scriptHydration(h.server, { head: "10" });
    scriptWrites(h.server, {
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as { id: string };
          return answers.created(
            wireItem({
              id: sent.id,
              version: 1,
              properties: { title: "kept" },
            }),
          );
        },
      ],
    });
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const created = await h.device.create({
      type: "core.note",
      properties: { title: "kept" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    const id = created.ok ? (created.value.item_id ?? "") : "";
    // The drain reads the item back once it is accepted; every read after
    // that is answered as `read` says.
    h.server.copyAnswer("GET", `/items/${id}`, held(id), read(id));
    expect((await h.device.drain()).ok).toBe(true);
    return h;
  }

  it("ends the catch-up where the server no longer holds an item it accepted from this device", async () => {
    // The witness: a server that holds the item at the version it answered.
    {
      const h = await drainedCreate("restored-receipt-held", held);
      const caught = await h.device.catchUp();
      expect(
        caught.ok ? "caught up" : caught.refusal.code,
        "a server that holds what it answered ended the catch-up",
      ).toBe("caught up");
      await h.stop();
      harness = undefined;
    }
    const h = await drainedCreate("restored-receipt-lost", () =>
      refusal(404, "not_found", "no such item"),
    );
    const caught = await h.device.catchUp();
    expect(
      caught.ok ? "caught up" : caught.refusal.code,
      "a server that no longer holds an item it accepted was taken as holding it",
    ).toBe("copy_expired");
  });

  const unreadable = [
    [
      "200 with a body that is no item",
      (): Answer => ({ kind: "json", status: 200, body: { item: "no item" } }),
    ],
    [
      "400 invalid_id",
      (): Answer => refusal(400, "invalid_id", "the id is not a UUIDv7"),
    ],
  ] as const;
  it.each(unreadable)(
    "sets aside a write whose item the server answers %s, and reads it no more",
    async (_answer, read) => {
      const h = await drainedCreate("restored-receipt-unreadable", read);
      const reads = (): number =>
        h.server.requests.filter((request) =>
          /^\/items\/[^/]+$/.test(request.pathname),
        ).length;
      const before = reads();
      const caught = await h.device.catchUp();
      expect(
        caught.ok ? "caught up" : caught.refusal.code,
        "an answer about one item stopped the catch-up",
      ).toBe("caught up");
      // The witness: the check read the item.
      expect(reads()).toBeGreaterThan(before);
      const checked = reads();
      const again = await h.device.catchUp();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      expect(reads(), "the device read again an item it had set aside").toBe(
        checked,
      );
    },
  );
});
