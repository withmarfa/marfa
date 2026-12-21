import { describe, it, expect, afterEach, vi } from "vitest";
import {
  acceptUploads,
  fileOf,
  hydratedHarness,
  scriptHydration,
  scriptWrites,
  startHarness,
  type Harness,
} from "./harness.js";
import {
  answers,
  writeAnswers,
  connected,
  copyHeadRead,
  itemsPage,
  copyItemEvent,
  copyStreamCursor,
  edgeTypeCatalog,
  refusal,
  SERVED_SOURCE,
  typeCatalog,
  wireItem,
} from "../../device/marfa-answers.js";
import { refusalLine } from "../../device/cli-adapter.js";
import type { Answer, Responder } from "../../device/scripted-server.js";
import type { ScriptedServer } from "../../device/scripted-server.js";

let harness: Harness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

const UNFINISHED = 3;

function creates(server: ScriptedServer): number {
  return server.requests.filter(
    (request) => request.method === "POST" && request.pathname === "/items",
  ).length;
}

function accepting(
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

describe("stopping a hydration", () => {
  it("reports canceled after a stopped head read ends or is refused, without retrying or changing the queue", async () => {
    for (const failure of [
      { kind: "sse", frames: [connected] },
      refusal(503, "unavailable", "try again"),
    ] satisfies Answer[]) {
      harness = await startHarness(`stop-head-${failure.kind}`);
      const { server, device } = harness;
      expect((await device.status()).ok).toBe(true);
      expect(
        (
          await device.create({
            type: "core.note",
            properties: { title: "saved before stop", body: "kept" },
          })
        ).ok,
      ).toBe(true);
      const queued = await device.queue();
      let release = (): void => {};
      const until = new Promise<void>((resolve) => (release = resolve));
      let gated = false;
      server.copyAnswer("GET", "/events", () =>
        gated ? { kind: "gated", until, then: failure } : failure,
      );
      const heads = () =>
        server.requests.filter((request) => request.pathname === "/events")
          .length;

      // The unstopped read meets the same failure; EOF retries three times.
      const failed = await device.hydrate(["core.note"], "library");
      expect(failed.ok ? "answered" : failed.refusal.code).toBe(
        failure.kind === "sse" ? "stream_incomplete" : "server",
      );
      expect(heads()).toBe(failure.kind === "sse" ? 3 : 1);
      const before = heads();
      gated = true;
      const hydrating = device.hold([
        "hydrate",
        "--type",
        "core.note",
        "--tier",
        "library",
      ]);
      try {
        await vi.waitFor(() => expect(heads()).toBe(before + 1), {
          timeout: 5_000,
          interval: 25,
        });
        hydrating.interrupt();
        await hydrating.stopRaised();
        expect(hydrating.exitCode(), hydrating.stderr).toBeNull();
        release();
        await vi.waitFor(() => expect(hydrating.exitCode()).not.toBeNull(), {
          timeout: 5_000,
          interval: 25,
        });
        await hydrating.exited();
        expect(hydrating.exitCode(), hydrating.stderr).toBe(UNFINISHED);
        expect(JSON.parse(hydrating.stderr).error.code).toBe("canceled");
      } finally {
        release();
        await hydrating.stop();
      }
      expect(heads(), "a stopped head read retried its failure").toBe(
        before + 1,
      );
      expect(await device.queue()).toEqual(queued);
      const status = await device.status();
      expect(status.ok && status.value.event_cursor).toBeNull();
      await harness.stop();
      harness = undefined;
    }
  });

  it("ends it between pages, leaving a copy marked partial and a queue that is as it was", async () => {
    harness = await startHarness("stop-hydrate");
    const { server, device } = harness;
    // The listing's first page is held back until the fixture lets it go, and
    // is scripted first because a door answers its scripts in order.
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    server.copyAnswer(
      "GET",
      "/items",
      {
        kind: "gated",
        until,
        then: itemsPage([], { nextCursor: "page-2" }),
      },
      itemsPage([]),
    );
    scriptHydration(server, { head: "10" });
    // A hydration reads again the item a queued create made, which the server
    // does not hold yet.
    server.copyAnswer(
      "GET",
      /^\/items\/[^/]+$/,
      refusal(404, "item_not_found", "none"),
    );
    expect((await device.status()).ok).toBe(true);
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "saved first", body: "saved first" },
        })
      ).ok,
    ).toBe(true);
    const queued = await device.queue();

    const itemReads = () =>
      server.requests.filter((request) => request.pathname === "/items").length;

    const hydrating = device.hold([
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    try {
      await vi.waitFor(
        () => {
          expect(itemReads(), hydrating.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      hydrating.interrupt();
      await hydrating.stopRaised();
      release();
      await hydrating.exited();
      expect(hydrating.exitCode(), hydrating.stderr).toBe(UNFINISHED);
      expect(JSON.parse(hydrating.stderr).error.code, hydrating.stderr).toBe(
        "canceled",
      );
    } finally {
      release();
      await hydrating.stop();
    }
    expect(
      itemReads(),
      "a page was asked for after the stop, so it ended no sooner than a call nobody stopped",
    ).toBe(1);

    const status = await device.status();
    expect(status.ok && status.value.hydration).toBe("in_progress");
    const read = await device.listAnswer();
    expect(
      read.ok ? read.value.completeness : read.refusal.code,
      "a copy whose hydration was stopped answered a read from the items it had taken as though they were the whole slice",
    ).toBe("partial");
    expect(await device.queue(), "the stop touched the queue").toEqual(queued);

    // The witness: the same copy hydrates whole when it is not stopped.
    const finished = await device.hydrate(["core.note"], "library");
    expect(finished.ok, JSON.stringify(finished)).toBe(true);
    const whole = await device.listAnswer();
    expect(whole.ok && whole.value.completeness).toBe("complete");
  });
});

describe("stopping a catch-up", () => {
  it("reports canceled after a stopped stream opening is refused, keeping its cursor and queue", async () => {
    harness = await hydratedHarness("stop-refused-catch-up", { head: "10" });
    const { server, device } = harness;
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "kept through stop", body: "kept" },
        })
      ).ok,
    ).toBe(true);
    const queued = await device.queue();
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    const failure = refusal(503, "unavailable", "try again");
    let gated = false;
    server.copyAnswer("GET", "/events", () =>
      gated ? { kind: "gated", until, then: failure } : failure,
    );
    // Spend the hydration's remaining replay answer before the failed read.
    expect((await device.catchUp()).ok).toBe(true);
    const failed = await device.catchUp();
    expect(failed.ok ? "answered" : failed.refusal.code).toBe("server");
    const events = () =>
      server.requests.filter((request) => request.pathname === "/events")
        .length;
    const before = events();
    gated = true;
    const catching = device.hold(["catch-up"]);
    try {
      await vi.waitFor(() => expect(events()).toBe(before + 1), {
        timeout: 5_000,
        interval: 25,
      });
      catching.interrupt();
      await catching.stopRaised();
      expect(catching.exitCode(), catching.stderr).toBeNull();
      release();
      await vi.waitFor(() => expect(catching.exitCode()).not.toBeNull(), {
        timeout: 5_000,
        interval: 25,
      });
      await catching.exited();
      expect(catching.exitCode(), catching.stderr).toBe(UNFINISHED);
      expect(JSON.parse(catching.stderr).error.code).toBe("canceled");
    } finally {
      release();
      await catching.stop();
    }
    expect(events()).toBe(before + 1);
    const status = await device.status();
    expect(
      status.ok && [status.value.hydration, status.value.event_cursor],
    ).toEqual(["complete", "10"]);
    expect(await device.queue()).toEqual(queued);
  });

  it("ends it while it waits on a stream, keeping the cursor it had", async () => {
    harness = await hydratedHarness("stop-catch-up", { head: "10" });
    const { server, device } = harness;
    let holding = true;
    server.copyAnswer("GET", "/events", () =>
      holding
        ? {
            kind: "sse",
            frames: [connected, copyStreamCursor("10")],
            hold: true,
          }
        : copyHeadRead("10"),
    );
    // A door answers its scripts in order, so the answer the hydration left
    // is spent by a catch-up that reaches the head, and the held stream is
    // the one the command below meets.
    expect((await device.catchUp()).ok).toBe(true);
    const events = () =>
      server.requests.filter((request) => request.pathname === "/events")
        .length;
    const before = events();
    const catching = device.hold(["catch-up"]);
    try {
      await vi.waitFor(
        () => {
          expect(events(), catching.stderr).toBe(before + 1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const raised = Date.now();
      catching.interrupt();
      await catching.exited();
      expect(catching.exitCode(), `${catching.stdout} ${catching.stderr}`).toBe(
        UNFINISHED,
      );
      expect(JSON.parse(catching.stderr).error.code).toBe("canceled");
      expect(
        Date.now() - raised,
        "the catch-up went on waiting on its stream after the stop",
      ).toBeLessThan(5_000);
    } finally {
      await catching.stop();
    }
    const status = await device.status();
    expect(
      status.ok && [status.value.hydration, status.value.event_cursor],
    ).toEqual(["complete", "10"]);

    // The witness: given a stream that reaches its head, the same command ends
    // by itself.
    holding = false;
    expect((await device.catchUp()).ok).toBe(true);
  });

  it("commits the cursor of the skipped events it took when it is stopped among them", async () => {
    harness = await hydratedHarness("stop-catch-up-skipped", { head: "10" });
    const { server, device } = harness;
    const skipped = (id: string, type: string) =>
      copyItemEvent(id, "item.created", wireItem({ id: `item-${id}`, type }));
    server.copyAnswer("GET", "/events", () => ({
      kind: "sse",
      frames: [
        connected,
        copyStreamCursor("30"),
        skipped("11", "core.bookmark"),
        skipped("12", "core.bookmark"),
        // A type the catalog lacks makes the device read the catalog before
        // it takes the event, which says it took the two above.
        skipped("13", "custom.unlisted"),
      ],
      hold: true,
    }));
    // A door answers its scripts in order, so the answer the hydration left is
    // spent by a catch-up that reaches the head, and the held stream is the
    // one the command below meets.
    expect((await device.catchUp()).ok).toBe(true);
    const requests = (path: string) =>
      server.requests.filter((request) => request.pathname === path).length;
    // The catch-up reads the catalog once as it starts, and again for the
    // event whose type it lacks.
    const before = requests("/types");
    const catching = device.hold(["catch-up"]);
    try {
      await vi.waitFor(
        () => {
          expect(requests("/types"), catching.stderr).toBe(before + 2);
        },
        { timeout: 10_000, interval: 25 },
      );
      catching.interrupt();
      await catching.exited();
      expect(catching.exitCode(), `${catching.stdout} ${catching.stderr}`).toBe(
        UNFINISHED,
      );
      expect(JSON.parse(catching.stderr).error.code).toBe("canceled");
    } finally {
      await catching.stop();
    }
    const status = await device.status();
    const stored = Number(status.ok ? status.value.event_cursor : Number.NaN);
    expect(
      stored,
      "the cursor stayed where the catch-up started, so the next one reads the skipped events again",
    ).toBeGreaterThanOrEqual(12);
    expect(
      stored,
      "the cursor passed an event the device was never sent",
    ).toBeLessThanOrEqual(13);
  });
});

describe("stopping a drain", () => {
  it("ends it without waiting on the write in flight, which the next drain sends again under its key", async () => {
    harness = await hydratedHarness("stop-drain", { head: "10" });
    const { server, device } = harness;
    for (const title of ["first", "second"]) {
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
    const taking = accepting(server);
    const replaying: Responder = (request) => {
      const answer = taking(request);
      return answer.kind === "json"
        ? { ...answer, headers: { "Idempotency-Replayed": "true" } }
        : answer;
    };
    scriptWrites(server, {
      create: [
        // Answered only once the test ends: a server holding the write, as
        // one taking an upload can, for longer than anyone waits.
        (request) => ({ kind: "gated", until, then: taking(request) }),
        replaying,
        taking,
      ],
    });
    const draining = device.hold(["drain"]);
    try {
      await vi.waitFor(
        () => {
          expect(creates(server), draining.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const stopped = Date.now();
      draining.interrupt();
      await draining.exited();
      expect(
        Date.now() - stopped,
        "the stopped drain waited on the write in flight",
      ).toBeLessThan(3_000);
      expect(draining.exitCode(), draining.stderr).toBe(UNFINISHED);
      expect(JSON.parse(refusalLine(draining.stderr)).error.code).toBe(
        "canceled",
      );
    } finally {
      await draining.stop();
    }
    expect(
      creates(server),
      "a write was sent after the stop, so it ended no sooner than a drain nobody stopped",
    ).toBe(1);
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => row.verdict),
      "the write in flight was given a verdict, or the one behind it was",
    ).toEqual([null, null]);

    // The witness: the next drain sends the write left in flight again
    // under its key, takes the server's replay, and sends the one behind it.
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    const posts = server.requests.filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    );
    expect(posts.length).toBe(3);
    expect(
      posts[1]?.headers["idempotency-key"],
      "the write left in flight was sent again under another key, so the server would write it twice",
    ).toBe(posts[0]?.headers["idempotency-key"]);
    expect(posts[1]?.body).toBe(posts[0]?.body);
    expect(drained.value.verdicts.map((verdict) => verdict.replayed)).toEqual([
      true,
      false,
    ]);
    const settled = await device.queue();
    expect(settled.ok && settled.value.map((row) => row.verdict)).toEqual([
      "accepted",
      "accepted",
    ]);
    release();
  });

  it("ends it without waiting on a tag write in flight, which the next drain sends again under its key", async () => {
    const id = "01a00000-0000-7000-8000-00000000000a";
    harness = await hydratedHarness("stop-drain-tag", {
      head: "10",
      items: {
        "core.note": [
          { item: { id, properties: { title: "held", body: "held" } } },
        ],
      },
    });
    const { server, device } = harness;
    const tagged = await device.addTag(id, "kept");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    const answer = writeAnswers.tags(["kept"]);
    scriptWrites(server, {
      read: [answers.updated(wireItem({ id }))],
      tags: [
        // Answered only once the test ends, as a server that holds a write.
        { kind: "gated", until, then: answer },
        answer.kind === "json"
          ? { ...answer, headers: { "Idempotency-Replayed": "true" } }
          : answer,
      ],
    });
    const tags = () =>
      server.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname === `/items/${id}/tags`,
      );
    const draining = device.hold(["drain"]);
    try {
      await vi.waitFor(
        () => {
          expect(tags().length, draining.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const stopped = Date.now();
      draining.interrupt();
      await draining.exited();
      expect(
        Date.now() - stopped,
        "the stopped drain waited on the tag write in flight",
      ).toBeLessThan(3_000);
      expect(draining.exitCode(), draining.stderr).toBe(UNFINISHED);
      expect(JSON.parse(refusalLine(draining.stderr)).error.code).toBe(
        "canceled",
      );
    } finally {
      await draining.stop();
    }
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((row) => row.verdict),
      "the tag write in flight was given a verdict",
    ).toEqual([null]);

    // The witness: the next drain sends the tag write again under its key
    // and takes the server's replay.
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    const sent = tags();
    expect(sent.length).toBe(2);
    expect(
      sent[1]?.headers["idempotency-key"],
      "the tag write left in flight was sent again under another key",
    ).toBe(sent[0]?.headers["idempotency-key"]);
    expect(sent[1]?.body).toBe(sent[0]?.body);
    expect(drained.value.verdicts.map((verdict) => verdict.replayed)).toEqual([
      true,
    ]);
    const settled = await device.queue();
    expect(settled.ok && settled.value.map((row) => row.verdict)).toEqual([
      "accepted",
    ]);
    release();
  });

  it("ends it without waiting on the natural-key lookup a create asks, leaving the queue as it was", async () => {
    harness = await hydratedHarness("stop-drain-lookup", { head: "10" });
    const { server, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "looked up", body: "looked up" },
      source: SERVED_SOURCE,
      sourceId: "looked-up-1",
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const row = wireItem({
      id: queued.value.item_id ?? "",
      type: "core.note",
      properties: { title: "looked up", body: "looked up" },
    });
    const before = await device.queue();
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    scriptWrites(server, {
      create: [answers.created(row)],
      // Answered only once the test ends: a server that holds the lookup for
      // longer than anyone waits.
      lookup: [{ kind: "gated", until, then: answers.lookup([]) }],
      read: [answers.updated(row)],
    });
    const lookups = () =>
      server.requests.filter(
        (request) =>
          request.method === "POST" && request.pathname === "/items/lookup",
      ).length;
    const draining = device.hold(["drain"]);
    try {
      await vi.waitFor(
        () => {
          expect(lookups(), draining.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const stopped = Date.now();
      draining.interrupt();
      await draining.exited();
      expect(
        Date.now() - stopped,
        "the stopped drain waited on the lookup in flight",
      ).toBeLessThan(3_000);
      expect(draining.exitCode(), draining.stderr).toBe(UNFINISHED);
      expect(JSON.parse(refusalLine(draining.stderr)).error.code).toBe(
        "canceled",
      );
    } finally {
      release();
      await draining.stop();
    }
    expect(
      creates(server),
      "a create was sent after the stop, so the stop did not end the drain",
    ).toBe(0);
    expect(await device.queue()).toEqual(before);

    // The witness: the same drain, with nothing held, sends the create.
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(creates(server)).toBe(1);
  });

  it("ends it without waiting on the read-back of an accepted write, which stays owed and is read by the next drain", async () => {
    harness = await hydratedHarness("stop-drain-read-back", { head: "10" });
    const { server, device } = harness;
    const queued = await device.create({
      type: "core.note",
      properties: { title: "read back", body: "read back" },
    });
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const row = wireItem({
      id: queued.value.item_id ?? "",
      type: "core.note",
      properties: { title: "read back", body: "read back" },
    });
    let release = (): void => {};
    const until = new Promise<void>((resolve) => (release = resolve));
    scriptWrites(server, {
      create: [answers.created(row)],
      read: [
        // Answered only once the test ends, after the create's verdict is kept.
        { kind: "gated", until, then: answers.updated(row) },
        answers.updated(row),
      ],
    });
    const reads = () =>
      server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${row.id}`,
      ).length;
    const draining = device.hold(["drain"]);
    try {
      await vi.waitFor(
        () => {
          expect(reads(), draining.stderr).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      const stopped = Date.now();
      draining.interrupt();
      await draining.exited();
      expect(
        Date.now() - stopped,
        "the stopped drain waited on the read-back in flight",
      ).toBeLessThan(3_000);
      expect(draining.exitCode(), draining.stderr).toBe(UNFINISHED);
      expect(JSON.parse(refusalLine(draining.stderr)).error.code).toBe(
        "canceled",
      );
    } finally {
      release();
      await draining.stop();
    }
    const queue = await device.queue();
    expect(
      queue.ok && queue.value.map((write) => write.verdict),
      "the verdict the server's answer gave was not kept",
    ).toEqual(["accepted"]);
    expect(creates(server)).toBe(1);

    // The read the stop cut short is made by the next drain, which sends
    // nothing again.
    const readsBefore = reads();
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    expect(
      reads(),
      "the read the stop cut short was not made again",
    ).toBeGreaterThan(readsBefore);
    expect(creates(server), "the accepted create was sent again").toBe(1);
  });
});

describe("a drain that is not stopped", () => {
  // An elapsed-time claim: a failed try leaves a drain that took the whole wait.
  it(
    "ends an upload the server stopped reading once it has been quiet for 60 seconds, as an unreachable server, leaving it queued for the next drain",
    { retry: 0, timeout: 150_000 },
    async () => {
      harness = await hydratedHarness("drain-quiet-upload", { head: "10" });
      const { server, device } = harness;
      const bytes = fileOf("large.bin", Buffer.alloc(24 * 1024 * 1024, 7));
      const put = await device.putBlob(bytes, "application/octet-stream");
      expect(put.ok, JSON.stringify(put)).toBe(true);
      server.stopReading("/blobs");
      const draining = device.hold(["drain"]);
      const started = Date.now();
      try {
        await draining.exited();
      } finally {
        await draining.stop();
      }
      const took = Date.now() - started;
      expect(
        took,
        "the drain ended before the upload had been quiet for 60 seconds",
      ).toBeGreaterThan(55_000);
      expect(
        took,
        "the drain waited on an upload the server had stopped reading",
      ).toBeLessThan(90_000);
      const report = JSON.parse(draining.stdout) as { unavailable: unknown };
      expect(report.unavailable, draining.stderr).not.toBeNull();
      const queue = await device.queue();
      expect(queue.ok && queue.value.map((row) => row.verdict)).toEqual([null]);

      // The witness: a server that reads takes the same upload at the next drain.
      server.readAgain("/blobs");
      acceptUploads(server);
      const again = await device.drain();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      const settled = await device.queue();
      expect(settled.ok && settled.value.map((row) => row.verdict)).toEqual([
        "accepted",
      ]);
    },
  );
});

describe("stopping a call that cannot be stopped at once", () => {
  it("ends the process on a second Ctrl-C, where a first one waits for the call to notice", async () => {
    harness = await startHarness("stop-twice");
    const { server, device } = harness;
    // A listing that is never answered, so no check is ever reached.
    server.copyAnswer("GET", "/items", { kind: "stall" });
    scriptHydration(server, { head: "10" });
    expect((await device.status()).ok).toBe(true);
    const hydrating = device.hold([
      "hydrate",
      "--type",
      "core.note",
      "--tier",
      "library",
    ]);
    try {
      await vi.waitFor(
        () => {
          expect(
            server.requests.filter((request) => request.pathname === "/items")
              .length,
            hydrating.stderr,
          ).toBe(1);
        },
        { timeout: 10_000, interval: 25 },
      );
      hydrating.interrupt();
      await hydrating.stopRaised();
      await new Promise((resolve) => setTimeout(resolve, 500));
      expect(
        hydrating.exitCode(),
        `a first Ctrl-C ended a call that had not yet reached a place to stop: ${hydrating.stderr}`,
      ).toBeNull();
      hydrating.interrupt();
      await vi.waitFor(
        () => {
          expect(hydrating.exitCode()).not.toBeNull();
        },
        { timeout: 5_000, interval: 25 },
      );
      expect(hydrating.exitCode()).toBe(130);
    } finally {
      await hydrating.stop();
    }
  });
});

describe("stopping a call whose first request is not answered", () => {
  async function stoppedWhileAsking(
    server: ScriptedServer,
    device: Harness["device"],
    command: string[],
    path: string,
  ): Promise<void> {
    // A server that takes the connection and never answers, as one still
    // being reached does.
    server.answer("GET", path, { kind: "stall" });
    const asked = () =>
      server.requests.filter((request) => request.pathname === path).length;
    // A copy hydrated before this may have asked the path already.
    const before = asked();
    const call = device.hold(command);
    try {
      await vi.waitFor(
        () => {
          expect(asked(), call.stderr).toBe(before + 1);
        },
        { timeout: 10_000, interval: 25 },
      );
      call.interrupt();
      await vi.waitFor(
        () => {
          expect(
            call.exitCode(),
            `${command[0]} went on waiting on its request after one Ctrl-C`,
          ).not.toBeNull();
        },
        { timeout: 2_000, interval: 25 },
      );
      expect(call.exitCode(), call.stderr).toBe(UNFINISHED);
      expect(JSON.parse(call.stderr).error.code).toBe("canceled");
    } finally {
      await call.stop();
    }
  }

  it("ends a hydration at once on Ctrl-C, while its head read still waits", async () => {
    harness = await startHarness("stop-unanswered-hydration");
    const { server, device } = harness;
    expect((await device.status()).ok).toBe(true);
    await stoppedWhileAsking(
      server,
      device,
      ["hydrate", "--type", "core.note", "--tier", "library"],
      "/events",
    );
    const status = await device.status();
    expect(status.ok && status.value.hydration).toBe("never");
  });

  it("ends a catch-up at once on Ctrl-C, while its catalog read still waits", async () => {
    harness = await startHarness("stop-unanswered-catch-up");
    const { server, device } = harness;
    let stalled = false;
    scriptHydration(server, {
      head: "10",
      edgeTypes: () => (stalled ? { kind: "stall" } : edgeTypeCatalog()),
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const before = await device.status();
    expect(before.ok && before.value.event_cursor).toBe("10");
    const asked = (path: string) =>
      server.requests.filter((request) => request.pathname === path).length;
    const hydrationAsked = asked("/edge-types");
    const streams = asked("/events");
    stalled = true;
    const call = device.hold(["catch-up"]);
    try {
      await vi.waitFor(
        () => {
          expect(asked("/edge-types"), call.stderr).toBe(hydrationAsked + 1);
        },
        { timeout: 10_000, interval: 25 },
      );
      call.interrupt();
      await vi.waitFor(
        () => {
          expect(
            call.exitCode(),
            "catch-up went on waiting on its catalog read after one Ctrl-C",
          ).not.toBeNull();
        },
        { timeout: 2_000, interval: 25 },
      );
      expect(call.exitCode(), call.stderr).toBe(UNFINISHED);
      expect(JSON.parse(call.stderr).error.code).toBe("canceled");
    } finally {
      await call.stop();
    }
    expect(asked("/events"), "the stopped catch-up opened its stream").toBe(
      streams,
    );
    const after = await device.status();
    expect(after.ok && after.value.event_cursor).toBe("10");
  });

  it("ends a read of the server's catalog at once on Ctrl-C, while it still waits", async () => {
    const reads: Array<[string[], string]> = [
      [["types", "served"], "/types"],
      [["edge-types", "served"], "/edge-types"],
    ];
    for (const [command, path] of reads) {
      harness = await startHarness(`stop-unanswered-${String(command[0])}`);
      const { server, device } = harness;
      // The catalog is read item types first, so the edge types wait only
      // once the item types are answered.
      if (path === "/edge-types") server.answer("GET", "/types", typeCatalog());
      expect((await device.status()).ok).toBe(true);
      await stoppedWhileAsking(server, device, command, path);
      const status = await device.status();
      expect(status.ok && status.value.catalog_version).toBeNull();
      await harness.stop();
      harness = undefined;
    }
  });

  it("ends a drain at once on Ctrl-C, while it still asks which instance the server is", async () => {
    harness = await hydratedHarness("stop-unanswered-drain", { head: "10" });
    const { server, device } = harness;
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "kept", body: "kept" },
        })
      ).ok,
    ).toBe(true);
    await stoppedWhileAsking(server, device, ["drain"], "/");
    const queue = await device.queue();
    expect(queue.ok && queue.value.map((row) => row.verdict)).toEqual([null]);
  });
});
