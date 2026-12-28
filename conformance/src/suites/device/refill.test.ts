import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { v7 as uuidv7 } from "uuid";
import { afterEach, describe, expect, it } from "vitest";
import {
  catchupTooOld,
  connected,
  copyHeadRead,
  copyReplay,
  copyStreamCursor,
  cursorAhead,
  edgesPage,
  answers,
  SCRIPTED_INSTANCE,
  SCRIPTED_REACH,
  writeAnswers,
  refusal,
  typeCatalog,
  wireEdge,
  wireItem,
  wireType,
  withMetadata,
  type WireEdgeOptions,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import {
  BUILT_FOR,
  type Answer,
  type ScriptedServer,
} from "../../device/scripted-server.js";
import {
  fileOf,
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

type Rows = Record<string, Array<{ item: WireItemOptions }>>;

async function agedOut(
  label: string,
  rows: Rows,
  options: {
    pageSize?: number;
    drop?: (offset: number) => boolean;
    before?: (h: Harness) => Promise<void>;
    instance?: () => string;
    reach?: () => string;
    catalog?: () => Answer;
  } = {},
): Promise<{
  h: Harness;
  head: { now: string };
  refuse: { head?: Answer; types?: Answer };
}> {
  harness = await startHarness(label);
  const h = harness;
  const head = { now: "10" };
  const refuse: { head?: Answer; types?: Answer } = {};
  let aging = false;
  const instance = options.instance;
  if (instance !== undefined)
    h.server.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance()),
    );
  scriptHydration(h.server, {
    head: () => head.now,
    catalog: () => refuse.types ?? options.catalog?.() ?? typeCatalog(),
    items: rows,
    pageSize: options.pageSize,
    drop: options.drop,
    instance: options.instance,
  });
  const named = (answer: Answer): Answer =>
    (options.instance === undefined && options.reach === undefined) ||
    answer.kind !== "sse"
      ? answer
      : {
          ...answer,
          frames: answer.frames.map((frame) => {
            if (
              frame.event !== "stream_cursor" &&
              frame.event !== "stream_live"
            )
              return frame;
            const data = { ...(frame.data as Record<string, unknown>) };
            if (options.instance !== undefined)
              data.instance_id = options.instance();
            if (options.reach !== undefined) data.reach = options.reach();
            return { ...frame, data };
          }),
        };
  h.server.copyAnswer("GET", "/events", (request) => {
    const cursor = request.headers["last-event-id"];
    if (cursor === undefined)
      return refuse.head ?? named(copyHeadRead(head.now));
    if (aging) {
      aging = false;
      head.now = "900";
      return named({
        kind: "sse",
        frames: [
          connected,
          copyStreamCursor("900"),
          catchupTooOld("500", cursor),
        ],
      });
    }
    return named(copyReplay(head.now, []));
  });
  expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
  const whole = await h.device.listAnswer();
  expect(
    whole.ok && whole.value.completeness,
    "the first hydration did not leave a whole copy, so nothing below is about an aged-out one",
  ).toBe("complete");
  await options.before?.(h);
  aging = true;
  const caught = await h.device.catchUp();
  expect(
    caught.ok ? "caught up" : caught.refusal.code,
    "the catch-up was not told its cursor aged out",
  ).toBe("copy_expired");
  return { h, head, refuse };
}

async function ids(
  h: Harness,
): Promise<{ ids: string[]; completeness: string }> {
  const listed = await h.device.listAnswer();
  expect(listed.ok, JSON.stringify(listed)).toBe(true);
  if (!listed.ok) throw new Error("unreachable: the assertion above threw");
  return {
    ids: listed.value.items.map((item) => item.id).sort(),
    completeness: listed.value.completeness,
  };
}

async function keptBlocked(h: Harness): Promise<Array<[string, string]>> {
  const queued = await h.device.queue();
  expect(queued.ok, JSON.stringify(queued)).toBe(true);
  if (!queued.ok) throw new Error("unreachable: the assertion above threw");
  for (const write of queued.value)
    expect(
      [write.verdict, write.reason],
      `${write.kind} of ${String(write.item_id)} was not held for the person`,
    ).toEqual(["blocked", "server_restored"]);
  return queued.value
    .map((write): [string, string] => [write.kind, write.item_id ?? ""])
    .sort((left, right) => left.join(" ").localeCompare(right.join(" ")));
}

async function hydration(h: Harness): Promise<string | undefined> {
  const status = await h.device.status();
  expect(status.ok, JSON.stringify(status)).toBe(true);
  return status.ok ? status.value.hydration : undefined;
}

async function refusedAgedOut(
  h: Harness,
  call: string,
  run: () => Promise<{ ok: boolean; refusal?: { code: string; raw: string } }>,
): Promise<void> {
  const asked = h.server.requests.length;
  const answer = await run();
  expect(
    answer.ok ? "answered" : answer.refusal?.code,
    `${call} of a stale copy was not refused copy_expired`,
  ).toBe("copy_expired");
  expect(
    answer.refusal?.raw,
    `${call} of a stale copy did not say its cursor aged out`,
  ).toContain("catchup_too_old");
  expect(
    h.server.requests.length,
    `${call} of a stale copy asked the server`,
  ).toBe(asked);
}

function scriptPin(server: ScriptedServer, item: WireItemOptions): void {
  server.copyAnswer("GET", `/items/${item.id}`, {
    kind: "json",
    status: 200,
    body: withMetadata(wireItem(item)),
  });
  server.copyAnswer("GET", `/items/${item.id}/edges`, edgesPage([]));
}

describe("a copy whose cursor aged out", () => {
  it("fills again in place, changing, adding and sweeping items", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "changed", properties: { title: "before" } } },
        { item: { id: "gone" } },
      ],
    };
    const { h } = await agedOut("refill-in-place", rows);

    rows["core.note"] = [
      { item: { id: "changed", version: 2, properties: { title: "after" } } },
      { item: { id: "added" } },
    ];
    expect(await ids(h)).toEqual({
      ids: ["changed", "gone"],
      completeness: "stale",
    });
    // An edge read joins items the refill may change, and its answer could not say which, so it waits for the refill.
    const edges = await h.device.edgesFrom("changed");
    expect(
      edges.ok ? "answered" : edges.refusal.code,
      "an aged-out copy answered an edge read it cannot mark stale",
    ).toBe("hydration_incomplete");

    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(
      refilled.ok && refilled.value.in_place,
      "the hydration cleared the aged-out copy first, so its items vanished while it ran",
    ).toBe(true);
    expect(refilled.ok && refilled.value.cursor).toBe("900");
    expect(
      await ids(h),
      "the refill left the copy unlike the server: an item it no longer holds stayed, or one it holds now is missing",
    ).toEqual({ ids: ["added", "changed"], completeness: "complete" });
    const changed = await h.device.get("changed");
    expect(changed.ok && changed.value.properties.title).toBe("after");
    expect(changed.ok && changed.value.version).toBe(2);
    // The witness: the whole copy answers the same edge read.
    expect((await h.device.edgesFrom("changed")).ok).toBe(true);
  });

  it("keeps a hidden item the copy held, at the version the server holds, and lets go of one the server no longer answers", async () => {
    const HIDDEN = "app.other.setting";
    const rows: Rows = { "core.note": [{ item: { id: "stays" } }] };
    const server: { version: number; purged: boolean } = {
      version: 1,
      purged: false,
    };
    const { h } = await agedOut("refill-hidden", rows, {
      catalog: () => typeCatalog([wireType(HIDDEN, { parent: "core.note" })]),
      before: async (held) => {
        for (const id of ["s1", "s2"]) {
          held.server.copyAnswer("GET", `/items/${id}`, () =>
            id === "s2" && server.purged
              ? refusal(404, "not_found", "gone")
              : {
                  kind: "json",
                  status: 200,
                  body: withMetadata(
                    wireItem({
                      id,
                      type: HIDDEN,
                      version: id === "s1" ? server.version : 1,
                    }),
                  ),
                },
          );
          held.server.copyAnswer("GET", `/items/${id}/edges`, edgesPage([]));
          expect((await held.device.pin(id)).ok).toBe(true);
        }
        const db = new DatabaseSync(held.device.store);
        try {
          db.prepare("DELETE FROM pins").run();
          for (const id of ["s1", "s2"])
            db.prepare(
              "INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'true')",
            ).run(`item_listed/${id}`);
        } finally {
          db.close();
        }
      },
    });
    server.version = 3;
    server.purged = true;

    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);

    const kept = await h.device.get("s1");
    expect(
      kept.ok,
      "the refill let go of a hidden item the copy held, which a catch-up keeps",
    ).toBe(true);
    expect(
      kept.ok && kept.value?.version,
      "the refill kept a hidden item at the version it held",
    ).toBe(3);
    expect(
      (await h.device.get("s2")).ok,
      "the refill kept a hidden item the server no longer answers",
    ).toBe(false);
  });

  it("answers stale through an interrupted refill, sweeping nothing, and carries on in place", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "a" } },
        { item: { id: "b" } },
        { item: { id: "c" } },
      ],
    };
    let dropping = false;
    const { h } = await agedOut("refill-interrupted", rows, {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });

    expect(await hydration(h)).toBe("stale");
    rows["core.note"] = [
      { item: { id: "a" } },
      { item: { id: "b", version: 2 } },
    ];
    dropping = true;
    const interrupted = await h.device.hydrate(["core.note"], "library");
    expect(
      interrupted.ok,
      "the refill was not interrupted, so nothing below is about one that was",
    ).toBe(false);
    expect(await ids(h)).toEqual({
      ids: ["a", "b", "c"],
      completeness: "stale",
    });
    expect(
      await hydration(h),
      "a refill broken off reported a first fill, not a stale copy",
    ).toBe("stale");
    await refusedAgedOut(h, "a drain part way through a refill", () =>
      h.device.drain(),
    );
    await refusedAgedOut(h, "a catch-up part way through a refill", () =>
      h.device.catchUp(),
    );

    const carried = await h.device.hydrate(["core.note"], "library");
    expect(carried.ok, JSON.stringify(carried)).toBe(true);
    expect(carried.ok && carried.value.resumed).toBe(true);
    expect(
      carried.ok && carried.value.in_place,
      "the hydration after an interrupted refill cleared the copy, so the items it kept in reach vanished",
    ).toBe(true);
    expect(await ids(h)).toEqual({ ids: ["a", "b"], completeness: "complete" });
    expect(await hydration(h)).toBe("complete");
  });

  it("keeps synced_at through an interrupted refill in place, and moves it when the refill completes", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "a" } },
        { item: { id: "b" } },
        { item: { id: "c" } },
      ],
    };
    let dropping = false;
    const { h } = await agedOut("refill-synced-at", rows, {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    const syncedAt = async (): Promise<string | null> => {
      const status = await h.device.status();
      expect(status.ok, JSON.stringify(status)).toBe(true);
      return status.ok ? status.value.synced_at : null;
    };
    const stamp = await syncedAt();
    expect(
      stamp,
      "the hydration before the copy went stale told no time",
    ).toMatch(/Z$/);
    await new Promise((resolve) => setTimeout(resolve, 20));

    dropping = true;
    const interrupted = await h.device.hydrate(["core.note"], "library");
    expect(
      interrupted.ok,
      "the refill was not interrupted, so nothing below is about one that was",
    ).toBe(false);
    expect(
      await hydration(h),
      "the interrupted hydration did not fill in place, so nothing below is about a refill",
    ).toBe("stale");
    expect(
      await syncedAt(),
      "a refill in place that has not completed moved or dropped the time the copy last synced",
    ).toBe(stamp);

    const carried = await h.device.hydrate(["core.note"], "library");
    expect(carried.ok, JSON.stringify(carried)).toBe(true);
    expect(carried.ok && carried.value.in_place).toBe(true);
    expect(
      Date.parse((await syncedAt()) ?? ""),
      "a refill in place that completed left the time of the hydration before it",
    ).toBeGreaterThan(Date.parse(stamp ?? ""));
  });

  it("clears rather than fill again where the log ends before the head its refill started from", async () => {
    const rows: Rows = {
      "core.note": [{ item: { id: "a" } }, { item: { id: "b" } }],
    };
    let dropping = false;
    const { h, head } = await agedOut("refill-restored", rows, {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    rows["core.note"] = [
      { item: { id: "a", version: 5, properties: { title: "a at 5" } } },
      { item: { id: "b" } },
    ];
    dropping = true;
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    const taken = await h.device.get("a");
    expect(
      taken.ok && taken.value.version,
      "the broken-off refill did not take the newer item, so nothing below shows it going",
    ).toBe(5);

    // The server is restored from a backup whose log ends at 2, before the head the refill started from, holding `a` at an earlier version.
    head.now = "2";
    rows["core.note"] = [
      { item: { id: "a", version: 2 } },
      { item: { id: "c" } },
    ];
    h.server.copyAnswer(
      "GET",
      "/items/b",
      refusal(404, "not_found", "no such item"),
    );
    const again = await h.device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(again.ok && again.value.restarted).toBe("head_past_log");
    expect(
      again.ok && again.value.in_place,
      "a refill of a restored server filled over items it may never have held",
    ).toBe(false);
    const restored = await h.device.get("a");
    expect(
      restored.ok && restored.value.version,
      "the copy kept a version the restored server never had",
    ).toBe(2);
    expect(await keptBlocked(h)).toEqual([
      ["create_item", "b"],
      ["update_item", "a"],
    ]);
    expect(await ids(h)).toEqual({
      ids: ["a", "b", "c"],
      completeness: "complete",
    });
  });

  async function refilledOverEarlier(
    label: string,
    read: WireItemOptions,
    history: WireItemOptions[] = [],
  ): Promise<{ h: Harness; reads: number }> {
    const rows: Rows = {
      "core.note": [
        { item: { id: "a", version: 5, properties: { title: "a at 5" } } },
      ],
    };
    const { h } = await agedOut(label, rows);
    rows["core.note"] = [
      { item: { id: "a", version: 2, properties: { title: "a at 2" } } },
    ];
    h.server.copyAnswer("GET", "/items/a", answers.updated(wireItem(read)));
    h.server.copyAnswer("GET", "/items/a/versions", {
      kind: "json",
      status: 200,
      body: { data: history.map(wireItem), next_cursor: null },
    });
    const asked = h.server.requests.length;
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);
    const reads = h.server.requests
      .slice(asked)
      .filter(
        (request) =>
          request.method === "GET" && request.pathname === "/items/a",
      ).length;
    return { h, reads };
  }

  it("puts back the item a refill in place lists at an earlier version than the copy held where the server holds it there", async () => {
    const { h, reads } = await refilledOverEarlier("refill-earlier-kept", {
      id: "a",
      version: 2,
      properties: { title: "a at 2" },
    });
    expect(
      reads,
      "the item the refill listed at an earlier version was not read",
    ).toBe(1);
    expect(await keptBlocked(h)).toEqual([["update_item", "a"]]);
    const held = await h.device.get("a");
    expect(held.ok && held.value.properties.title).toBe("a at 5");
  });

  it("takes the item a refill in place lists at an earlier version than the copy held where the server holds it later, keeping nothing", async () => {
    // The listing page was read before a write moved `a` on, so a read by id finds it past the copy's version, which its history holds.
    const { h, reads } = await refilledOverEarlier(
      "refill-earlier-later",
      {
        id: "a",
        version: 6,
        properties: { title: "a at 6" },
        updated_at: "2026-09-19T00:00:00.000Z",
      },
      [{ id: "a", version: 5, properties: { title: "a at 5" } }],
    );
    expect(
      reads,
      "the item the refill listed at an earlier version was not read",
    ).toBe(1);
    expect(await keptBlocked(h)).toEqual([]);
    const held = await h.device.get("a");
    expect(
      held.ok && [held.value.version, held.value.properties.title],
    ).toEqual([6, "a at 6"]);
  });

  it("ends the stale copy when its refill reads another instance", async () => {
    const rows: Rows = {
      "core.note": [{ item: { id: "a" } }, { item: { id: "b" } }],
    };
    let instance = "01900000-0000-7000-8000-00000000aaaa";
    let dropping = false;
    const { h } = await agedOut("refill-other-instance", rows, {
      pageSize: 1,
      instance: () => instance,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    expect(await hydration(h)).toBe("stale");

    instance = "01900000-0000-7000-8000-00000000bbbb";
    dropping = true;
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    expect(
      await hydration(h),
      "a copy built under another instance stayed stale",
    ).toBe("in_progress");
    const listed = await h.device.listAnswer();
    expect(listed.ok && listed.value.completeness).toBe("partial");
    expect(
      listed.ok && listed.value.items.map((item) => item.id),
      "items read from the other instance were answered beside the ones it never held",
    ).toEqual(["a"]);
  });

  it("keeps a pinned item and an item a queued write names through the sweep", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "swept" } },
        { item: { id: "written" } },
        { item: { id: "stays" } },
      ],
    };
    const { h } = await agedOut("refill-keeps", rows, {
      before: async (held) => {
        scriptPin(held.server, { id: "pinned", tier: "feed" });
        expect((await held.device.pin("pinned")).ok).toBe(true);
      },
    });
    const edit = await h.device.update("written", {
      version: 1,
      properties: { title: "waiting" },
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    const queued = await h.device.queue();

    rows["core.note"] = [{ item: { id: "stays" } }];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);

    // The witness: an item the walk did not bring went.
    const swept = await h.device.get("swept");
    expect(swept.ok, "the sweep kept an item the server no longer lists").toBe(
      false,
    );
    const pinned = await h.device.get("pinned");
    expect(pinned.ok, "the sweep took a pinned item").toBe(true);
    const written = await h.device.get("written");
    expect(
      written.ok,
      "the sweep took an item a queued write names, so the person's edit has nothing to show against",
    ).toBe(true);
    expect(written.ok && written.value.properties.title).toBe("waiting");
    expect(await h.device.queue()).toEqual(queued);
  });

  it("queues writes while it refills, sends none, and lays a newer page under them", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "held", properties: { title: "server", body: "old" } } },
      ],
    };
    const { h } = await agedOut("refill-writes", rows);

    const edit = await h.device.update("held", {
      version: 1,
      properties: { title: "mine" },
    });
    expect(
      edit.ok,
      `a copy whose cursor aged out refused an edit of an item it holds: ${JSON.stringify(edit)}`,
    ).toBe(true);
    const created = await h.device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    const queued = await h.device.queue();
    expect(queued.ok && queued.value).toHaveLength(2);
    expect(
      queued.ok && queued.value.find((write) => write.item_id === "held"),
    ).toMatchObject({ base_version: 1 });

    await refusedAgedOut(h, "a drain", () => h.device.drain());
    await refusedAgedOut(h, "a catch-up", () => h.device.catchUp());

    rows["core.note"] = [
      {
        item: {
          id: "held",
          version: 2,
          properties: { title: "server", body: "new" },
        },
      },
    ];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);
    const shown = await h.device.get("held");
    expect(shown.ok, JSON.stringify(shown)).toBe(true);
    if (shown.ok) {
      expect(
        shown.value.properties.title,
        "the newer page replaced the person's waiting edit",
      ).toBe("mine");
      expect(
        shown.value.properties.body,
        "the newer page was not laid under the waiting edit",
      ).toBe("new");
    }
    expect(await h.device.queue()).toEqual(queued);
  });
});

describe("a stale copy and its follow", () => {
  it("refuses a follow before a refill begins, and waits out one broken off, sending nothing", async () => {
    const rows: Rows = {
      "core.note": [{ item: { id: "a" } }, { item: { id: "b" } }],
    };
    let dropping = false;
    const { h } = await agedOut("refill-follow", rows, {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    const asked = h.server.requests.length;
    const started = Date.now();
    const refused = await h.device.follow(5);
    expect(
      refused.ok ? "waited" : refused.refusal.code,
      "a follow on a stale copy no refill has begun waited for a hydration nobody asked for",
    ).toBe("copy_expired");
    expect(Date.now() - started).toBeLessThan(4_000);
    expect(
      h.server.requests.length,
      "the refused follow asked the server",
    ).toBe(asked);

    dropping = true;
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    const broken = h.server.requests.length;
    const waited = await h.device.follow(1);
    expect(
      waited.ok,
      `a follow on a copy part way through a refill was refused: ${JSON.stringify(waited)}`,
    ).toBe(true);
    expect(waited.ok && waited.value.changes).toEqual([]);
    expect(
      h.server.requests.slice(broken),
      "a follow waiting for a refill asked the server",
    ).toEqual([]);

    // The witness: once the refill completes, the same follow asks for its
    // stream.
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const whole = h.server.requests.length;
    expect((await h.device.follow(1)).ok).toBe(true);
    expect(
      h.server.requests
        .slice(whole)
        .filter((request) => request.pathname === "/events").length,
    ).toBeGreaterThan(0);
  });
});

describe("a refill's sweep", () => {
  it("keeps the items a queued edge write names and the edge itself", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "from" } },
        { item: { id: "aimed" } },
        { item: { id: "swept" } },
      ],
    };
    // The edge write is made while the copy is whole, since a copy that is not whole refuses one (`device/write-edge-refused-incomplete`).
    const { h } = await agedOut("refill-keeps-edge-ends", rows, {
      before: async (whole) => {
        const linked = await whole.device.createEdge({
          source: "from",
          target: "aimed",
          type: "core.related",
        });
        expect(linked.ok, JSON.stringify(linked)).toBe(true);
      },
    });
    const queued = await h.device.queue();
    expect(queued.ok && queued.value).toHaveLength(1);

    rows["core.note"] = [];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);

    // The witness: an item nothing names went.
    expect(
      (await h.device.get("swept")).ok,
      "the sweep kept an item the server no longer lists",
    ).toBe(false);
    for (const end of ["from", "aimed"]) {
      expect(
        (await h.device.get(end)).ok,
        `the sweep took ${end}, an end of an edge the person is still waiting to send`,
      ).toBe(true);
    }
    const edges = await h.device.edgesFrom("from");
    expect(edges.ok, JSON.stringify(edges)).toBe(true);
    expect(
      edges.ok && edges.value.map((edge) => edge.to_id),
      "the sweep took the edge a queued write names",
    ).toEqual(["aimed"]);
    expect(await h.device.queue()).toEqual(queued);
  });

  it("keeps the edges a queued create carries and the items they point to", async () => {
    const [aimed, swept] = [uuidv7(), uuidv7()];
    const rows: Rows = {
      "core.note": [
        { item: { id: "held" } },
        { item: { id: aimed } },
        { item: { id: swept } },
      ],
    };
    let made = "";
    const { h } = await agedOut("refill-keeps-create-edges", rows, {
      before: async (whole) => {
        const queued = await whole.device.create({
          type: "core.note",
          properties: { title: "new" },
          edges: { "core.related": [aimed] },
        });
        expect(queued.ok, JSON.stringify(queued)).toBe(true);
        made = (queued.ok && queued.value.item_id) || "";
      },
    });

    rows["core.note"] = [{ item: { id: "held" } }];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    expect(refilled.ok && refilled.value.in_place).toBe(true);

    // The witness: an item nothing names went.
    expect(
      (await h.device.get(swept)).ok,
      "the sweep kept an item the server no longer lists",
    ).toBe(false);
    expect(
      (await h.device.get(aimed)).ok,
      "the sweep took the item an edge of a waiting create points to",
    ).toBe(true);
    const edges = await h.device.edgesFrom(made);
    expect(edges.ok, JSON.stringify(edges)).toBe(true);
    expect(
      edges.ok && edges.value.map((edge) => edge.to_id),
      "the sweep took the edge the person made their new item with",
    ).toEqual([aimed]);
  });

  it("lets go of an item it kept only for a link once the link's last write is answered or withdrawn", async () => {
    const [withdrawn, refused, carried] = [uuidv7(), uuidv7(), uuidv7()];
    const rows: Rows = {
      "core.note": [
        { item: { id: "from" } },
        { item: { id: withdrawn } },
        { item: { id: refused } },
        { item: { id: carried } },
      ],
    };
    const { h } = await agedOut("refill-lets-go-of-ends", rows, {
      before: async (whole) => {
        for (const target of [withdrawn, refused, refused]) {
          const linked = await whole.device.createEdge({
            source: "from",
            target,
            type: "core.related",
          });
          expect(linked.ok, JSON.stringify(linked)).toBe(true);
        }
        const made = await whole.device.create({
          type: "core.note",
          properties: { title: "new" },
          edges: { "core.related": [carried] },
        });
        expect(made.ok, JSON.stringify(made)).toBe(true);
      },
    });
    rows["core.note"] = [{ item: { id: "from" } }];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok && refilled.value.in_place).toBe(true);
    const drained = async (): Promise<[string[], boolean[]]> => {
      expect((await h.device.drain()).ok).toBe(true);
      const queued = await h.device.queue();
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      const held = [];
      for (const id of ["from", withdrawn, refused, carried])
        held.push((await h.device.get(id)).ok);
      return [
        queued.ok ? queued.value.map((write) => String(write.verdict)) : [],
        held,
      ];
    };
    const queued = await h.device.queue();
    const [toWithdrawn, , , create] = queued.ok ? queued.value : [];
    const gone = refusal(404, "item_not_found", "No such item");
    const row = wireItem({
      id: create?.item_id ?? "",
      properties: { title: "new" },
    });
    scriptWrites(h.server, {
      edges: [answers.keyReused(), gone, answers.serverFault(), gone],
      create: [answers.created(row)],
      read: [
        (request) =>
          request.pathname.endsWith(create?.item_id ?? "-")
            ? answers.updated(row)
            : gone,
      ],
    });
    h.server.copyAnswer("GET", /^\/edges\/[^/]+$/, gone);
    h.server.copyAnswer(
      "GET",
      `/items/${row.id as string}/edges`,
      edgesPage([]),
    );
    expect(await drained(), "a write that waits kept no item").toEqual([
      ["blocked", "refused", "null", "null"],
      [true, true, true, true],
    ]);
    expect((await h.device.withdraw(toWithdrawn?.id ?? "")).ok).toBe(true);
    expect(await drained()).toEqual([
      ["refused", "refused", "accepted"],
      [true, false, false, false],
    ]);
  });

  it("lets go of an item it kept only for a row write once the last write that waits on it is answered or withdrawn", async () => {
    const left = {
      accepted: uuidv7(),
      refused: uuidv7(),
      withdrawn: uuidv7(),
      edited: uuidv7(),
      waiting: uuidv7(),
    };
    const pinned = uuidv7();
    const all = [...Object.values(left), pinned];
    const log = (id: string): WireItemOptions => ({ id, type: "user.log" });
    const rows: Rows = { "core.note": all.map((id) => ({ item: log(id) })) };
    const { h } = await agedOut("refill-lets-go-of-rows", rows, {
      catalog: () =>
        typeCatalog([
          wireType("user.log", {
            parent: "core.note",
            tables: { lines: { columns: { text: { type: "string" } } } },
          }),
        ]),
      before: async ({ device }) => {
        const edited = await device.update(left.edited, {
          properties: { title: "mine" },
          version: 1,
        });
        expect(edited.ok, JSON.stringify(edited)).toBe(true);
        for (const id of [pinned, ...Object.values(left)]) {
          const wrote = await device.writeRows(id, "lines", [
            { op: "put", id: uuidv7(), values: { text: "mine" } },
          ]);
          expect(wrote.ok, JSON.stringify(wrote)).toBe(true);
        }
      },
    });
    // Another client moved each to the feed, which the slice leaves out.
    const moved = (id: string): Record<string, unknown> =>
      wireItem({ ...log(id), version: 2, tier: "feed" });
    h.server.copyAnswer("GET", /^\/items\/[^/]+$/, (request) =>
      answers.updated(moved(request.pathname.split("/").at(-1) ?? "")),
    );
    rows["core.note"] = [];
    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok && refilled.value.in_place).toBe(true);
    expect((await h.device.pin(pinned)).ok).toBe(true);

    let reached = false;
    scriptWrites(h.server, {
      update: [refusal(400, "validation_error", "Not a title it takes")],
    });
    h.server.answer("POST", /\/tables\/lines\/rows$/, (request) => {
      const id = request.pathname.split("/")[2];
      if (id === left.refused)
        return refusal(400, "validation_error", "Not a row it takes");
      if (id === left.withdrawn) return answers.keyReused();
      if (id === left.waiting && !reached) return answers.serverFault();
      const { operations } = JSON.parse(request.body) as {
        operations: { id: string }[];
      };
      return {
        kind: "json",
        status: 200,
        body: {
          batch: uuidv7(),
          last_activity_at: "2026-01-02T00:00:00.000Z",
          results: operations.map((row) => ({
            id: row.id,
            outcome: "created",
            version: 1,
          })),
        },
      };
    });
    const held = async (): Promise<string[]> => {
      const kept = [];
      for (const [name, id] of Object.entries({ ...left, pinned }))
        if ((await h.device.get(id)).ok) kept.push(name);
      return kept;
    };
    // The witness: the refill kept each while its write waited.
    expect(await held()).toEqual([...Object.keys(left), "pinned"]);
    expect((await h.device.drain()).ok).toBe(true);
    expect(await held()).toEqual(["withdrawn", "waiting", "pinned"]);

    const queued = await h.device.queue();
    const blocked = queued.ok
      ? queued.value.find((write) => write.verdict === "blocked")
      : undefined;
    expect((await h.device.withdraw(blocked?.id ?? "")).ok).toBe(true);
    reached = true;
    expect((await h.device.drain()).ok).toBe(true);
    expect(await held()).toEqual(["pinned"]);
  });
});

describe("a stale copy before its refill reads a page", () => {
  it("clears rather than fill again where the server was restored before its refill began", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "a", version: 5, properties: { title: "a at 5" } } },
      ],
    };
    const { h, head } = await agedOut("refill-restored-first", rows);
    const held = await h.device.get("a");
    expect(held.ok && held.value.version).toBe(5);

    // The server is restored from a backup whose log ends at 2, before the cursor 10 the copy held, holding `a` at an earlier version.
    head.now = "2";
    rows["core.note"] = [
      { item: { id: "a", version: 2 } },
      { item: { id: "c" } },
    ];
    const again = await h.device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(
      again.ok && again.value.in_place,
      "a refill of a restored server filled over items it may never have held",
    ).toBe(false);
    expect(await ids(h)).toEqual({ ids: ["a", "c"], completeness: "complete" });
    const restored = await h.device.get("a");
    expect(
      restored.ok && restored.value.version,
      "the copy kept a version the restored server never had",
    ).toBe(2);
    expect(await keptBlocked(h)).toEqual([["update_item", "a"]]);
  });

  it("keeps what the copy held through an interrupted fill of a server restored behind it", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "a", version: 5, properties: { title: "a at 5" } } },
        { item: { id: "b" } },
      ],
    };
    let dropping = false;
    const { h, head } = await agedOut("refill-restored-interrupted", rows, {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    head.now = "2";
    rows["core.note"] = [
      { item: { id: "a", version: 2 } },
      { item: { id: "c" } },
    ];
    h.server.copyAnswer(
      "GET",
      "/items/b",
      refusal(404, "not_found", "no such item"),
    );
    dropping = true;
    expect(
      (await h.device.hydrate(["core.note"], "library")).ok,
      "the fill was not interrupted, so nothing below is about one that was",
    ).toBe(false);
    expect(
      (await h.device.queue()).ok && (await keptBlocked(h)),
      "an interrupted fill queued what it had not yet compared",
    ).toEqual([]);

    const again = await h.device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(await keptBlocked(h)).toEqual([
      ["create_item", "b"],
      ["update_item", "a"],
    ]);
  });

  it("fills in place from a head level with the cursor the copy held", async () => {
    const rows: Rows = { "core.note": [{ item: { id: "a" } }] };
    const { h, head } = await agedOut("refill-level-head", rows);
    head.now = "10";
    const again = await h.device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(again.ok && again.value.in_place).toBe(true);
  });

  it("ends the stale copy when the server refuses the credential or the reach before the refill reads a page", async () => {
    const rows: Rows = { "core.note": [{ item: { id: "a" } }] };
    // The witness: a refusal that says nothing of the credential or the
    // reach leaves the copy stale.
    {
      const { h, refuse } = await agedOut("refill-unavailable", rows);
      refuse.head = refusal(503, "unavailable", "try again later");
      expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
      expect(await hydration(h)).toBe("stale");
      await h.stop();
      harness = undefined;
    }
    for (const [door, answer, reason] of [
      [
        "head",
        refusal(401, "unauthorized", "Invalid or missing credential"),
        "credential_ended",
      ],
      [
        "types",
        refusal(409, "reach_changed", "the reach has changed"),
        "reach_changed",
      ],
    ] as const) {
      const { h, refuse } = await agedOut(`refill-${reason}`, rows);
      refuse[door] = answer;
      const refused = await h.device.hydrate(["core.note"], "library");
      expect(
        refused.ok ? "hydrated" : refused.refusal.code,
        `${reason}: the refill was not refused copy_expired`,
      ).toBe("copy_expired");
      expect(refused.ok ? "" : refused.refusal.raw).toContain(reason);
      expect(
        await hydration(h),
        `${reason}: the copy stayed stale, answering items the server may no longer let the credential read`,
      ).toBe("expired");
      const read = await h.device.list();
      expect(
        read.ok ? "answered" : read.refusal.code,
        `${reason}: the copy still answered reads`,
      ).toBe("hydration_incomplete");
      const write = await h.device.update("a", {
        version: 1,
        properties: { title: "refused" },
      });
      expect(
        write.ok ? "queued" : write.refusal.code,
        `${reason}: the copy still took a write`,
      ).toBe("hydration_incomplete");
      await h.stop();
      harness = undefined;
    }
  });
});

describe("an edge write to a copy that is not whole", () => {
  const link = {
    id: "link",
    from_id: "from",
    to_id: "to",
    edge_type: "references",
  };
  const linked: Rows = {
    "core.note": [
      {
        item: {
          id: "from",
          edges: {
            references: { data: [wireEdge(link)], next_cursor: null },
          },
        },
      },
      { item: { id: "to" } },
      { item: { id: "other" } },
    ],
  };

  it("refuses an edge write while the copy is stale, queueing nothing, and takes it once the copy is whole", async () => {
    const { h } = await agedOut("refill-edge-writes", linked);
    const writes: Array<
      [string, () => Promise<{ ok: boolean; refusal?: { code: string } }>]
    > = [
      [
        "a create",
        () =>
          h.device.createEdge({
            source: "from",
            target: "other",
            type: "references",
          }),
      ],
      [
        "an edit",
        () =>
          h.device.updateEdge("link", {
            properties: { weight: 2 },
            version: 1,
          }),
      ],
      [
        "a move",
        () =>
          h.device.updateEdge("link", {
            properties: {},
            version: 1,
            to_id: "other",
          }),
      ],
      ["a delete", () => h.device.deleteEdge("link")],
    ];
    for (const [write, run] of writes) {
      const answer = await run();
      expect(
        answer.ok ? "queued" : answer.refusal?.code,
        `${write} of an edge was queued while a page still to arrive could bring the server's edge beneath it`,
      ).toBe("hydration_incomplete");
    }
    const queued = await h.device.queue();
    expect(queued.ok && queued.value).toEqual([]);
    expect(
      (
        await h.device.update("from", {
          version: 1,
          properties: { title: "mine" },
        })
      ).ok,
    ).toBe(true);

    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    // The witness: the whole copy takes the same writes.
    for (const [write, run] of writes.slice(0, 2)) {
      const answer = await run();
      expect(answer.ok, `${write}: ${JSON.stringify(answer)}`).toBe(true);
    }
  });

  it("refuses an edge write part way through a first fill", async () => {
    harness = await startHarness("first-fill-edge-writes");
    const { device } = harness;
    let dropping = true;
    scriptHydration(harness.server, {
      head: "10",
      pageSize: 1,
      items: linked,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(false);
    const created = await device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const edge = await device.createEdge({
      source: created.value.item_id ?? "",
      target: "from",
      type: "references",
    });
    expect(
      edge.ok ? "queued" : edge.refusal.code,
      "an edge write was queued part way through a first fill",
    ).toBe("hydration_incomplete");
    const queued = await device.queue();
    expect(queued.ok && queued.value).toHaveLength(1);
  });

  it("queues a body edit with links while the copy is stale, and reads its links once the server answers it", async () => {
    const rows: Rows = {
      "core.note": [
        { item: { id: "host", properties: { title: "host", body: "none" } } },
        { item: { id: "other" } },
      ],
    };
    const { h } = await agedOut("refill-body-links", rows);
    const edit = await h.device.update("host", {
      version: 1,
      properties: { body: "see [[other]]" },
    });
    expect(
      edit.ok,
      `a stale copy refused a body edit of an item it holds: ${JSON.stringify(edit)}`,
    ).toBe(true);
    const queued = await h.device.queue();
    expect(
      queued.ok && queued.value.map((write) => write.kind),
      "the body edit queued an edge write while the copy was not whole",
    ).toEqual(["update_item"]);

    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const answered = wireItem({
      id: "host",
      version: 2,
      properties: { title: "host", body: "see [[other]]" },
    });
    scriptWrites(h.server, {
      update: [answers.updated(answered)],
      read: [answers.updated(answered)],
    });
    expect((await h.device.drain()).ok).toBe(true);
    const made: Record<string, WireEdgeOptions> = {};
    scriptWrites(h.server, {
      edges: [
        (request) => {
          const sent = JSON.parse(request.body) as WireEdgeOptions;
          made[sent.id] = sent;
          return writeAnswers.edge(sent);
        },
      ],
    });
    h.server.copyAnswer("GET", /^\/edges\/[^/]+$/, (request) => ({
      kind: "json",
      status: 200,
      body: {
        edge: wireEdge(made[request.pathname.slice("/edges/".length)]),
      },
    }));
    const asked = h.server.requests.length;
    expect((await h.device.drain()).ok).toBe(true);
    expect(
      h.server.requests
        .slice(asked)
        .filter(
          (request) =>
            request.method === "POST" && request.pathname === "/edges",
        )
        .map((request) => {
          const sent = JSON.parse(request.body) as {
            from_id: string;
            to_id: string;
          };
          return [sent.from_id, sent.to_id];
        }),
      "the body's link was not read once the server answered the edit",
    ).toEqual([["host", "other"]]);
  });
});

describe("a copy that expired for another reason", () => {
  it("refuses reads and clears before it fills again", async () => {
    harness = await startHarness("refill-not-aged");
    const { server, device } = harness;
    scriptHydration(server, {
      head: "10",
      items: { "core.note": [{ item: { id: "first" } }] },
    });
    server.copyAnswer(
      "GET",
      "/events",
      {
        kind: "sse",
        frames: [connected, copyStreamCursor("7"), cursorAhead("10", "7")],
      },
      copyHeadRead("7"),
      copyReplay("7", []),
    );
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect((await device.catchUp()).ok).toBe(false);

    const read = await device.list();
    expect(read.ok, "a copy that follows another log answered reads").toBe(
      false,
    );
    if (!read.ok) expect(read.refusal.code).toBe("hydration_incomplete");
    const write = await device.create({
      type: "core.note",
      properties: { title: "refused", body: "refused" },
    });
    expect(write.ok, "a copy that follows another log took a write").toBe(
      false,
    );

    const again = await device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(
      again.ok && again.value.in_place,
      "a copy that followed another log was filled over what it held",
    ).toBe(false);
    const listed = await device.listAnswer();
    expect(listed.ok && listed.value.completeness).toBe("complete");
  });
});

describe("a copy a first hydration is filling", () => {
  it("takes writes to the items it holds and new ones, sending none until it is whole", async () => {
    harness = await startHarness("first-fill-writes");
    const { server, device } = harness;
    let dropping = true;
    scriptHydration(server, {
      head: "10",
      pageSize: 1,
      items: {
        "core.note": [
          {
            item: { id: "held", properties: { title: "server", body: "old" } },
          },
          { item: { id: "later" } },
        ],
      },
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    expect((await device.hydrate(["core.note"], "library")).ok).toBe(false);
    const filling = await device.listAnswer();
    expect(filling.ok && filling.value.completeness).toBe("partial");
    expect(filling.ok && filling.value.items.map((item) => item.id)).toEqual([
      "held",
    ]);

    const edit = await device.update("held", {
      version: 1,
      properties: { title: "mine" },
    });
    expect(
      edit.ok,
      `a copy part way through its first fill refused an edit of an item it holds: ${JSON.stringify(edit)}`,
    ).toBe(true);
    const created = await device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    const unheld = await device.update("later", {
      version: 1,
      properties: { title: "refused" },
    });
    expect(
      unheld.ok,
      "a copy took an edit of an item it has not read, writing from a version it never saw",
    ).toBe(false);
    if (!unheld.ok) expect(unheld.refusal.code).toBe("hydration_incomplete");
    const queued = await device.queue();
    expect(queued.ok && queued.value).toHaveLength(2);

    const sentBefore = server.requests.length;
    const drained = await device.drain();
    expect(drained.ok ? "drained" : drained.refusal.code).toBe(
      "hydration_incomplete",
    );
    expect(server.requests.length, "the refused drain asked the server").toBe(
      sentBefore,
    );

    const whole = await device.hydrate(["core.note"], "library");
    expect(whole.ok, JSON.stringify(whole)).toBe(true);
    expect(whole.ok && whole.value.in_place).toBe(false);
    const shown = await device.get("held");
    expect(shown.ok && shown.value.properties.title).toBe("mine");
    expect(await device.queue()).toEqual(queued);
  });

  it("takes files added alone or attached to an item it holds, sending none until it is whole", async () => {
    harness = await startHarness("first-fill-files");
    const h = harness;
    const { server, device } = h;
    let dropping = true;
    scriptHydration(server, {
      head: "10",
      pageSize: 1,
      items: {
        "core.note": [{ item: { id: "held" } }, { item: { id: "later" } }],
      },
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    expect(
      (await device.hydrate(["core.note", "core.file"], "library")).ok,
    ).toBe(false);
    expect(await hydration(h)).toBe("in_progress");

    const added = await device.addFile(fileOf("alone.bin", "twelve bytes"));
    expect(
      added.ok,
      `a copy part way through its first fill refused a new file: ${JSON.stringify(added)}`,
    ).toBe(true);
    const attached = await device.attach(
      "held",
      fileOf("photo.bin", "fifteen bytes!!"),
    );
    expect(
      attached.ok,
      `a copy part way through its first fill refused a file attached to an item it holds: ${JSON.stringify(attached)}`,
    ).toBe(true);
    const unheld = await device.attach(
      "later",
      fileOf("other.bin", "nine byt"),
    );
    expect(
      unheld.ok ? "attached" : unheld.refusal.code,
      "a copy attached a file to an item it has not read",
    ).toBe("hydration_incomplete");
    const queued = await device.queue();
    expect(queued.ok && queued.value).toHaveLength(5);
    expect(
      server.requests.filter((request) =>
        request.pathname.startsWith("/blobs"),
      ),
      "a copy part way through its first fill sent an upload",
    ).toEqual([]);

    const whole = await device.hydrate(["core.note", "core.file"], "library");
    expect(whole.ok, JSON.stringify(whole)).toBe(true);
    expect(await device.queue()).toEqual(queued);
  });
});

describe("a restore while the copy is not whole", () => {
  type Refusable = Promise<{ ok: boolean; refusal?: { code: string } }>;

  async function queuedById(h: Harness, id: string): Promise<void> {
    const restored = await h.device.restoreItem(id);
    expect(
      restored.ok,
      `a copy that is not whole refused a restore of ${id}: ${JSON.stringify(restored)}`,
    ).toBe(true);
    if (!restored.ok) return;
    expect(restored.value).toMatchObject({
      kind: "restore_item",
      item_id: id,
      base_version: null,
      body: {},
    });
    const twice = await h.device.restoreItem(id);
    expect(
      twice.ok ? "queued" : twice.refusal.code,
      `a second restore of ${id} was queued while the first waits`,
    ).toBe("invalid");
  }

  async function refused(call: string, run: () => Refusable): Promise<void> {
    const answer = await run();
    expect(
      answer.ok ? "taken" : answer.refusal?.code,
      `the witness: ${call} was taken`,
    ).toBe("hydration_incomplete");
  }

  async function unsent(h: Harness, refusedWith: string): Promise<void> {
    const asked = h.server.requests.length;
    const drained = await h.device.drain();
    expect(drained.ok ? "drained" : drained.refusal.code).toBe(refusedWith);
    expect(
      h.server.requests.length,
      "a drain of a copy that is not whole asked the server",
    ).toBe(asked);
  }

  async function sentOnce(h: Harness, ids: string[]): Promise<void> {
    for (const id of ids) {
      const answered = answers.updated(wireItem({ id, version: 2 }));
      h.server.answer("POST", `/items/${id}/restore`, answered);
      h.server.copyAnswer("GET", `/items/${id}`, answered);
    }
    const drained = await h.device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(drained.value.verdicts.map((verdict) => verdict.verdict)).toEqual(
      ids.map(() => "accepted"),
    );
    for (const id of ids)
      expect(
        h.server.requests
          .filter(
            (request) =>
              request.method === "POST" &&
              request.pathname === `/items/${id}/restore`,
          )
          .map((request) => JSON.parse(request.body) as unknown),
        `the restore of ${id} was not sent once, by id`,
      ).toEqual([{}]);
  }

  it("queues a restore of an item it does not hold part way through a first fill, sending it once the copy is whole", async () => {
    harness = await startHarness("restore-first-fill");
    const h = harness;
    let dropping = true;
    scriptHydration(h.server, {
      head: "10",
      pageSize: 1,
      items: {
        "core.note": [{ item: { id: "held" } }, { item: { id: "later" } }],
      },
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    expect(await hydration(h)).toBe("in_progress");
    await refused("a tag on an item the copy does not hold", () =>
      h.device.addTag("later", "mine"),
    );

    await queuedById(h, "binned");
    const filling = await h.device.listAnswer({ allStates: true });
    expect(
      filling.ok && filling.value.items.map((item) => item.id),
      "the restore entered an item the copy does not hold",
    ).toEqual(["held"]);
    await unsent(h, "hydration_incomplete");

    const whole = await h.device.hydrate(["core.note"], "library");
    expect(whole.ok, JSON.stringify(whole)).toBe(true);
    await sentOnce(h, ["binned"]);
  });

  it("queues a restore of an item it does not hold while the copy is stale, sending it once the copy is whole", async () => {
    const { h } = await agedOut("restore-stale", {
      "core.note": [{ item: { id: "kept" } }],
    });
    await refused("a tag on an item the copy does not hold", () =>
      h.device.addTag("binned", "mine"),
    );

    await queuedById(h, "binned");
    expect(
      (await ids(h)).ids,
      "the restore entered an item the copy does not hold",
    ).toEqual(["kept"]);
    await unsent(h, "copy_expired");

    const refilled = await h.device.hydrate(["core.note"], "library");
    expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
    await sentOnce(h, ["binned"]);
  });

  it("queues a restore by id while the copy is expired, of an item it holds or not, and sends it once the copy is whole", async () => {
    harness = await startHarness("restore-expired");
    const h = harness;
    scriptHydration(h.server, {
      head: "10",
      items: {
        "core.note": [
          { item: { id: "first" } },
          {
            item: {
              id: "held",
              state: "trashed",
              trashed_at: "2026-09-18T00:00:00.000Z",
            },
          },
        ],
      },
    });
    h.server.copyAnswer(
      "GET",
      "/events",
      {
        kind: "sse",
        frames: [connected, copyStreamCursor("7"), cursorAhead("10", "7")],
      },
      copyHeadRead("7"),
      copyReplay("7", []),
    );
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect((await h.device.catchUp()).ok).toBe(false);
    expect(await hydration(h)).toBe("expired");
    await refused("a delete of an item the copy holds", () =>
      h.device.deleteItem("first"),
    );

    await queuedById(h, "held");
    await queuedById(h, "binned");
    await unsent(h, "copy_expired");

    const again = await h.device.hydrate(["core.note"], "library");
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(again.ok && again.value.in_place).toBe(false);
    const shown = await h.device.get("held");
    expect(
      shown.ok && shown.value.state,
      "the waiting restore was not laid over the item the fill brought back",
    ).toBe("active");
    await sentOnce(h, ["held", "binned"]);
  });
});

describe("a fill asked to happen only in place", () => {
  async function kept(
    h: Harness,
  ): Promise<{ queue: unknown; files: unknown } & Record<string, unknown>> {
    const status = await h.device.status();
    // The default budget follows the volume's free bytes, which other processes change between the two reads.
    if (status.ok && status.value.file_cache.setting === "default") {
      status.value.file_cache.budget = null;
    }
    const listed = await h.device.listAnswer();
    const queue = await h.device.queue();
    const held = listed.ok ? listed.value.items.map((item) => item.id) : [];
    const edges = await Promise.all(
      held.map(async (id) => ({
        id,
        from: await h.device.edgesFrom(id),
        to: await h.device.edgesTo(id),
      })),
    );
    const blobs = queue.ok
      ? queue.value.flatMap((write) => (write.blob ? [write.blob] : []))
      : [];
    const files = await Promise.all(
      blobs.map(async (hash) => {
        const at = await h.device.blob(hash);
        return {
          hash,
          bytes: at.ok ? readFileSync(at.value.path).toString("base64") : at,
        };
      }),
    );
    return { status, listed, queue, edges, files };
  }

  async function refusedInPlace(
    h: Harness,
    reason: string,
    types: string[] = ["core.note"],
    tier: "library" | "feed" | "all" = "library",
  ): Promise<void> {
    const before = await kept(h);
    const refused = await h.device.hydrate(types, tier, { inPlaceOnly: true });
    expect(
      refused.ok ? "filled" : refused.refusal.code,
      `an in-place fill went ahead where it could not be in place: ${JSON.stringify(refused)}`,
    ).toBe("copy_expired");
    expect(refused.ok ? "" : refused.refusal.raw).toContain(reason);
    expect(
      await kept(h),
      "a refused in-place fill changed the copy, its edges, its state, its queue or its files",
    ).toEqual(before);
  }

  async function staleWithWrites(
    label: string,
    options: Parameters<typeof agedOut>[2] = {},
  ): Promise<Awaited<ReturnType<typeof agedOut>> & { rows: Rows }> {
    const link = {
      id: "a-b",
      from_id: "a",
      to_id: "b",
      edge_type: "references",
    };
    const rows: Rows = {
      "core.note": [
        {
          item: {
            id: "a",
            properties: { title: "server", body: "a" },
            edges: {
              references: { data: [wireEdge(link)], next_cursor: null },
            },
          },
        },
        { item: { id: "b" } },
      ],
    };
    const aged = await agedOut(label, rows, options);
    const edit = await aged.h.device.update("a", {
      version: 1,
      properties: { title: "mine" },
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    const created = await aged.h.device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    const attached = await aged.h.device.attach(
      "b",
      fileOf("kept.bin", "kept bytes"),
    );
    expect(attached.ok, JSON.stringify(attached)).toBe(true);
    aged.h.server.copyAnswer(
      "GET",
      /^\/items\/[^/]+$/,
      refusal(404, "not_found", "No such item"),
    );
    const status = await aged.h.device.status();
    expect(
      status.ok && status.value.edges,
      "the stale copy holds no edge, so nothing below shows one kept",
    ).toBeGreaterThan(0);
    expect(await hydration(aged.h)).toBe("stale");
    return { ...aged, rows };
  }

  it("fills a stale copy in place, keeping its queue and its files", async () => {
    const { h, rows } = await staleWithWrites("in-place-only-fills");
    const queued = await h.device.queue();
    expect(queued.ok && queued.value).toHaveLength(5);
    const upload = queued.ok
      ? queued.value.find((write) => write.kind === "upload_blob")
      : undefined;
    expect(upload?.blob, "no upload was queued with the file").toBeTruthy();
    rows["core.note"] = [
      {
        item: {
          id: "a",
          version: 2,
          properties: { title: "server", body: "newer" },
        },
      },
      { item: { id: "b" } },
    ];
    const filled = await h.device.hydrate(["core.note"], "library", {
      inPlaceOnly: true,
    });
    expect(filled.ok, JSON.stringify(filled)).toBe(true);
    expect(filled.ok && filled.value.in_place).toBe(true);
    expect(await h.device.queue()).toEqual(queued);
    const shown = await h.device.get("a");
    expect(shown.ok && shown.value.properties.title).toBe("mine");
    expect(shown.ok && shown.value.properties.body).toBe("newer");
    const bytes = await h.device.blob(upload?.blob ?? "");
    expect(
      bytes.ok,
      `the file's bytes were not kept: ${JSON.stringify(bytes)}`,
    ).toBe(true);
    expect(
      h.server.requests.filter((request) =>
        request.pathname.startsWith("/blobs"),
      ),
      "the in-place fill sent the queued upload",
    ).toEqual([]);
  });

  it("carries on an interrupted in-place fill in place", async () => {
    let dropping = false;
    const { h, rows } = await staleWithWrites("in-place-only-resumed", {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    const queued = await h.device.queue();
    rows["core.note"] = [
      { item: { id: "a", version: 2 } },
      { item: { id: "b" } },
    ];
    dropping = true;
    const interrupted = await h.device.hydrate(["core.note"], "library", {
      inPlaceOnly: true,
    });
    expect(
      interrupted.ok ? "filled" : interrupted.refusal.code,
      "the in-place fill was not interrupted, so nothing below is about one that was",
    ).not.toBe("filled");
    expect(interrupted.ok ? "" : interrupted.refusal.code).not.toBe(
      "copy_expired",
    );
    expect(await hydration(h)).toBe("stale");
    expect((await ids(h)).ids).toContain("b");

    const carried = await h.device.hydrate(["core.note"], "library", {
      inPlaceOnly: true,
    });
    expect(carried.ok, JSON.stringify(carried)).toBe(true);
    expect(carried.ok && carried.value.resumed).toBe(true);
    expect(carried.ok && carried.value.in_place).toBe(true);
    expect(await h.device.queue()).toEqual(queued);
    expect(await hydration(h)).toBe("complete");
  });

  it("refuses to fill from another instance, leaving the copy as it was", async () => {
    let instance = "01900000-0000-7000-8000-00000000aaaa";
    const { h } = await staleWithWrites("in-place-only-instance", {
      instance: () => instance,
    });
    instance = "01900000-0000-7000-8000-00000000bbbb";
    await refusedInPlace(h, "instance_changed");

    // The witness: asked for any fill, the same hydration replaces the copy.
    const replaced = await h.device.hydrate(["core.note"], "library");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  it("refuses to fill under another reach, leaving the copy as it was", async () => {
    let reach = SCRIPTED_REACH;
    const { h } = await staleWithWrites("in-place-only-reach", {
      reach: () => reach,
    });
    reach = "b".repeat(64);
    await refusedInPlace(h, "reach_changed");
    expect(
      await hydration(h),
      "the refused copy no longer reads stale, so an app cannot tell it was kept",
    ).toBe("stale");

    // The witness: asked for any fill, the same hydration ends the stale
    // copy before it reads a page.
    await h.device.hydrate(["core.note"], "library");
    expect(await hydration(h)).not.toBe("stale");
  });

  it("refuses to fill another slice, leaving the copy as it was", async () => {
    const { h } = await staleWithWrites("in-place-only-slice");
    await refusedInPlace(h, "slice_changed", ["core.note"], "all");

    // The witness: asked for any fill, the same slice replaces the copy.
    const replaced = await h.device.hydrate(["core.note"], "all");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  it("refuses to fill a copy whose server was restored, leaving the copy as it was", async () => {
    const { h, head } = await staleWithWrites("in-place-only-restored");
    head.now = "2";
    await refusedInPlace(h, "head_past_log");

    const replaced = await h.device.hydrate(["core.note"], "library");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  it("refuses to fill a copy whose interrupted refill the log fell behind, leaving the copy as it was", async () => {
    let dropping = false;
    const { h, head, rows } = await staleWithWrites("in-place-only-restart", {
      pageSize: 1,
      drop: () => {
        if (!dropping) return false;
        dropping = false;
        return true;
      },
    });
    rows["core.note"] = [{ item: { id: "a" } }, { item: { id: "b" } }];
    dropping = true;
    const interrupted = await h.device.hydrate(["core.note"], "library", {
      inPlaceOnly: true,
    });
    expect(
      interrupted.ok ? "filled" : interrupted.refusal.code,
      "the in-place fill was not interrupted, so nothing below is about one that was",
    ).not.toBe("filled");
    expect(await hydration(h)).toBe("stale");
    // The interrupted refill started from the head the aged-out catch-up read, 900. A log ending at 50 is past the cursor the copy held when it went stale, 10, but behind where that refill started.
    head.now = "50";
    await refusedInPlace(h, "head_past_log");

    // The witness: asked for any fill, the same hydration clears the copy,
    // reading the server for the edge it held, which the restored server
    // lacks.
    h.server.copyAnswer(
      "GET",
      "/edges/a-b",
      refusal(404, "not_found", "no such edge"),
    );
    const replaced = await h.device.hydrate(["core.note"], "library");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.restarted).toBe("head_past_log");
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  it("ends the stale copy when the server refuses the credential or the reach to a fill only in place", async () => {
    for (const [door, answer, reason] of [
      [
        "head",
        refusal(401, "unauthorized", "Invalid or missing credential"),
        "credential_ended",
      ],
      [
        "types",
        refusal(409, "reach_changed", "the reach has changed"),
        "reach_changed",
      ],
    ] as const) {
      const { h, refuse } = await staleWithWrites(`in-place-only-${reason}`);
      const queued = await h.device.queue();
      expect(queued.ok && queued.value.length).toBeGreaterThan(0);
      refuse[door] = answer;
      const refused = await h.device.hydrate(["core.note"], "library", {
        inPlaceOnly: true,
      });
      expect(
        refused.ok ? "filled" : refused.refusal.code,
        `${reason}: the fill was not refused copy_expired`,
      ).toBe("copy_expired");
      expect(refused.ok ? "" : refused.refusal.raw).toContain(reason);
      expect(
        await hydration(h),
        `${reason}: the copy stayed stale, answering items the server may no longer let the credential read`,
      ).toBe("expired");
      expect(
        await h.device.queue(),
        `${reason}: the queue was not kept`,
      ).toEqual(queued);
      await h.stop();
      harness = undefined;
    }
  });

  it("refuses to fill a copy a drain expired for another instance, naming the instance", async () => {
    harness = await startHarness("in-place-only-drain-instance");
    const h = harness;
    let instance = SCRIPTED_INSTANCE;
    h.server.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance),
    );
    scriptHydration(h.server, {
      head: "10",
      items: { "core.note": [{ item: { id: "a" } }] },
      instance: () => instance,
    });
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const created = await h.device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    instance = "00000000-0000-7000-8000-0000000000ff";
    const drained = await h.device.drain();
    expect(drained.ok ? "drained" : drained.refusal.code).toBe("copy_expired");
    await refusedInPlace(h, "instance_changed");

    // The witness: asked for any fill, the same hydration replaces the copy.
    const replaced = await h.device.hydrate(["core.note"], "library");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  it("refuses to fill a copy that is not stale, leaving it as it was", async () => {
    harness = await startHarness("in-place-only-whole");
    const h = harness;
    scriptHydration(h.server, {
      head: "10",
      items: { "core.note": [{ item: { id: "a" } }] },
    });
    await refusedInPlace(h, "not_stale");
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const created = await h.device.create({
      type: "core.note",
      properties: { title: "new", body: "new" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    await refusedInPlace(h, "not_stale");

    // The witness: asked for any fill, the same hydration replaces the copy.
    const replaced = await h.device.hydrate(["core.note"], "library");
    expect(replaced.ok, JSON.stringify(replaced)).toBe(true);
    expect(replaced.ok && replaced.value.in_place).toBe(false);
  });

  /** A current copy of `a`, `b` and `gone`, holding a write in each state a drain leaves one in and a file. */
  async function currentWithWrites(
    label: string,
    options: {
      dropping?: () => boolean;
      reach?: () => string;
      instance?: () => string;
    } = {},
  ): Promise<{
    h: Harness;
    head: { now: string };
    refuse: { head?: Answer; types?: Answer; log?: () => Answer };
    rows: Rows;
  }> {
    harness = await startHarness(label);
    const h = harness;
    const head = { now: "10" };
    const refuse: { head?: Answer; types?: Answer; log?: () => Answer } = {};
    const rows: Rows = {
      "core.note": [
        { item: { id: "a", properties: { title: "server", body: "a" } } },
        { item: { id: "b" } },
        { item: { id: "gone" } },
      ],
    };
    const instance = options.instance ?? (() => SCRIPTED_INSTANCE);
    h.server.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance()),
    );
    scriptHydration(h.server, {
      head: () => head.now,
      catalog: () => refuse.types ?? typeCatalog(),
      items: rows,
      pageSize: 1,
      drop: () => options.dropping?.() ?? false,
      instance,
    });
    const named = (answer: Answer): Answer =>
      answer.kind !== "sse"
        ? answer
        : {
            ...answer,
            frames: answer.frames.map((frame) =>
              frame.event === "stream_cursor" || frame.event === "stream_live"
                ? {
                    ...frame,
                    data: {
                      ...(frame.data as Record<string, unknown>),
                      instance_id: instance(),
                      reach: options.reach?.() ?? SCRIPTED_REACH,
                    },
                  }
                : frame,
            ),
          };
    h.server.copyAnswer("GET", "/events", (request) => {
      if (request.headers["last-event-id"] === undefined)
        return refuse.head ?? named(copyHeadRead(head.now));
      return refuse.log?.() ?? named(copyReplay(head.now, []));
    });
    scriptWrites(h.server, {
      update: [refusal(422, "validation_error", "not a title")],
      create: [answers.unauthorized()],
      read: [
        (request) => {
          const id = request.pathname.split("/").at(-1) ?? "";
          const row = [...rows["core.note"]!, ...(rows.unlisted ?? [])].find(
            ({ item }) => item.id === id,
          );
          return row
            ? answers.updated(wireItem(row.item))
            : refusal(404, "not_found", "No such item");
        },
      ],
    });
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    const write = async (
      asked: Promise<{ ok: boolean; refusal?: unknown }>,
    ): Promise<void> => {
      const queued = await asked;
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    };
    await write(
      h.device.update("b", { version: 1, properties: { title: "refused" } }),
    );
    await write(
      h.device.create({
        type: "core.note",
        properties: { title: "parked", body: "parked" },
      }),
    );
    expect((await h.device.drain()).ok).toBe(true);
    await write(
      h.device.update("a", { version: 1, properties: { title: "mine" } }),
    );
    await write(h.device.attach("b", fileOf("kept.bin", "kept bytes")));
    const queued = await h.device.queue();
    expect(
      queued.ok &&
        queued.value.map((row) => [row.kind, row.verdict, row.reason]),
      "the queue does not hold a write in each state, so nothing below shows each kept",
    ).toEqual([
      ["update_item", "refused", expect.any(String)],
      ["create_item", "blocked", "credential_refused"],
      ["update_item", null, null],
      ["upload_blob", null, null],
      ["create_item", null, null],
      ["create_edge", null, null],
    ]);
    expect(await hydration(h)).toBe("complete");
    return { h, head, refuse, rows };
  }

  it("fills a current copy again in place, keeping a write in every state, its files and its pins", async () => {
    const { h, rows } = await currentWithWrites("refill-current");
    rows["core.note"]!.push({ item: { id: "added" } });
    expect((await h.device.pin("gone")).ok).toBe(true);
    // Another client moves the pinned item to the feed, which the slice leaves out.
    rows.unlisted = [{ item: { id: "gone", tier: "feed" } }];
    const before = await kept(h);
    rows["core.note"] = rows["core.note"]!.filter(
      ({ item }) => item.id !== "gone",
    );
    rows["core.note"]![0] = {
      item: {
        id: "a",
        version: 2,
        properties: { title: "server", body: "newer" },
      },
    };
    const sent = h.server.requests.length;

    const filled = await h.device.refill();
    expect(filled.ok, JSON.stringify(filled)).toBe(true);
    if (!filled.ok) return;
    expect(
      [filled.value.in_place, filled.value.types, filled.value.tier],
      "the refill did not fill the slice the copy holds in place",
    ).toEqual([true, ["core.note"], "library"]);
    const after = await kept(h);
    expect(after.queue, "a refill changed the queue").toEqual(before.queue);
    expect(after.files, "a refill lost the bytes of a waiting upload").toEqual(
      before.files,
    );
    expect(await hydration(h)).toBe("complete");
    expect((await ids(h)).ids).toEqual(
      expect.arrayContaining(["a", "added", "b", "gone"]),
    );
    const shown = await h.device.get("a");
    expect(shown.ok && shown.value.properties).toMatchObject({
      title: "mine",
      body: "newer",
    });
    expect(
      h.server.requests
        .slice(sent)
        .filter((request) => request.method !== "GET")
        .map((request) => `${request.method} ${request.pathname}`)
        .filter((asked) => !asked.endsWith("/items/bulk-get")),
      "a refill sent something",
    ).toEqual([]);

    // The witness: with its pin gone, the next refill sweeps the item the server no longer lists.
    expect((await h.device.unpin("gone")).ok).toBe(true);
    expect((await h.device.refill()).ok).toBe(true);
    expect((await ids(h)).ids).not.toContain("gone");
  });

  it("leaves a current copy as it was where the server cannot be reached or refuses it", async () => {
    let reach = SCRIPTED_REACH;
    let instance = SCRIPTED_INSTANCE;
    const { h, head, refuse } = await currentWithWrites("refill-refused", {
      reach: () => reach,
      instance: () => instance,
    });
    const before = await kept(h);
    const unchanged = async (why: string, code: string): Promise<void> => {
      const refused = await h.device.refill();
      expect(
        refused.ok ? "filled" : refused.refusal.code,
        `${why}: ${JSON.stringify(refused)}`,
      ).toBe(code);
      if (code === "copy_expired")
        expect(refused.ok ? "" : refused.refusal.raw).toContain(why);
      expect(
        await kept(h),
        `${why}: a refused refill changed the copy, its state, its queue or its files`,
      ).toEqual(before);
    };
    refuse.head = { kind: "drop" };
    await unchanged("no head", "network");
    refuse.head = refusal(401, "unauthorized", "Invalid or missing credential");
    await unchanged("credential_ended", "copy_expired");
    delete refuse.head;
    refuse.types = refusal(503, "unavailable", "busy");
    await unchanged("no catalog", "server");
    refuse.types = refusal(409, "reach_changed", "the reach has changed");
    await unchanged("reach_changed", "copy_expired");
    delete refuse.types;
    refuse.log = () => refusal(503, "unavailable", "busy");
    await unchanged("no log", "server");
    refuse.log = () => refusal(409, "log_went_back", "another event is there");
    await unchanged("head_past_log", "copy_expired");
    // The reach changes once the head has been read under the old one.
    refuse.log = () => {
      reach = "b".repeat(64);
      return refusal(409, "reach_changed", "the reach has changed");
    };
    await unchanged("reach_changed", "copy_expired");
    delete refuse.log;
    reach = SCRIPTED_REACH;
    head.now = "2";
    await unchanged("head_past_log", "copy_expired");
    head.now = "10";
    reach = "b".repeat(64);
    await unchanged("reach_changed", "copy_expired");
    reach = SCRIPTED_REACH;
    instance = "01900000-0000-7000-8000-00000000bbbb";
    await unchanged("instance_changed", "copy_expired");

    // The witness: once the server answers as the copy knows it, the same call fills.
    instance = SCRIPTED_INSTANCE;
    const filled = await h.device.refill();
    expect(filled.ok, JSON.stringify(filled)).toBe(true);
  });

  it("answers stale once a refill of a current copy is cut short, and the next fill carries on in place", async () => {
    let pages = Infinity;
    const { h } = await currentWithWrites("refill-cut", {
      dropping: () => (pages -= 1) < 0,
    });
    const held = await ids(h);
    const queued = await h.device.queue();
    for (const next of [
      () => h.device.refill(),
      () => h.device.hydrate(["core.note"], "library"),
    ]) {
      pages = 1;
      const cut = await h.device.refill();
      expect(
        cut.ok,
        "the refill was not cut, so nothing below is about one that was",
      ).toBe(false);
      expect(await hydration(h)).toBe("stale");
      expect(await ids(h)).toEqual({ ids: held.ids, completeness: "stale" });
      expect(await h.device.queue()).toEqual(queued);

      pages = Infinity;
      const carried = await next();
      expect(carried.ok, JSON.stringify(carried)).toBe(true);
      expect(
        carried.ok && [carried.value.resumed, carried.value.in_place],
      ).toEqual([true, true]);
      expect(await ids(h)).toEqual(held);
      expect(await h.device.queue()).toEqual(queued);
    }
  });

  it("refuses to fill again a copy that holds no whole slice, asking the server nothing", async () => {
    harness = await startHarness("refill-no-slice");
    const h = harness;
    const drop = { now: true };
    const refuse: { head?: Answer } = {};
    scriptHydration(h.server, {
      head: "10",
      items: { "core.note": [{ item: { id: "a" } }, { item: { id: "b" } }] },
      pageSize: 1,
      drop: (offset) => drop.now && offset === 1,
    });
    h.server.copyAnswer(
      "GET",
      "/events",
      () => refuse.head ?? copyHeadRead("10"),
    );
    const refused = async (state: string, code: string): Promise<void> => {
      const asked = h.server.requests.length;
      expect(await hydration(h)).toBe(state);
      const answer = await h.device.refill();
      expect(answer.ok ? "filled" : answer.refusal.code, state).toBe(code);
      expect(await hydration(h)).toBe(state);
      expect(h.server.requests.length, `${state}: the server was asked`).toBe(
        asked,
      );
    };
    expect((await h.device.status()).ok).toBe(true);
    await refused("never", "no_cursor");
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    await refused("in_progress", "hydration_incomplete");
    refuse.head = refusal(401, "unauthorized", "Invalid or missing credential");
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(false);
    await refused("expired", "copy_expired");

    // The witness: once a hydration has made the copy whole, the same call fills it.
    delete refuse.head;
    drop.now = false;
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect((await h.device.refill()).ok).toBe(true);
  });

  it("registers no declared type where it fills a copy again", async () => {
    const { h } = await currentWithWrites("refill-declares");
    const registered: string[] = [];
    h.server.answer("POST", "/types", (request) => {
      const sent = JSON.parse(request.body) as { id: string };
      registered.push(sent.id);
      return { kind: "json", status: 201, body: sent };
    });
    const declared = await h.device.declareTypes([
      { id: "app.dish.entry", fields: { title: { type: "string" } } },
    ]);
    expect(declared.ok, JSON.stringify(declared)).toBe(true);
    expect((await h.device.refill()).ok).toBe(true);
    expect(registered).toEqual([]);

    // The witness: a hydration registers it.
    expect((await h.device.hydrate(["core.note"], "library")).ok).toBe(true);
    expect(registered).toEqual(["app.dish.entry"]);
  });
});
