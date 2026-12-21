import { afterEach, describe, expect, it } from "vitest";
import {
  answers,
  connected,
  copyItemEvent,
  copyReplay,
  copyStreamCursor,
  refusal,
  scriptedFingerprint,
  wireItem,
  withMetadata,
} from "../../device/marfa-answers.js";
import type { Answer } from "../../device/scripted-server.js";
import {
  scriptHydration,
  scriptWrites,
  startHarness,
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

  it("ends the catch-up and keeps the copy where the stream does not say it compared the fingerprint", async () => {
    // A proxy that drops `X-Marfa-Cursor-Fingerprint` leaves a server that compares nothing.
    const unchecked = copyStreamCursor("11");
    const h = await tookEleven("resume-unchecked", () => ({
      kind: "sse",
      frames: [
        connected,
        {
          ...unchecked,
          data: {
            ...(unchecked.data as Record<string, unknown>),
            cursor_fingerprint: scriptedFingerprint("11"),
          },
        },
        copyItemEvent("12", "item.created", wireItem({ id: "n2" })),
      ],
    }));
    const again = await h.device.catchUp();
    expect(
      again.ok ? "caught up" : again.refusal.code,
      "a resume the server did not say it compared was read as the same log",
    ).toBe("stream_incomplete");
    const status = await h.device.status();
    expect(
      status.ok && [status.value.hydration, status.value.event_cursor],
      "a resume the server did not compare expired the copy or took what followed",
    ).toEqual(["complete", "11"]);
    expect((await h.device.get("n2")).ok).toBe(false);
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
