import { cpSync } from "node:fs";
import { dirname } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import { advanceClock } from "../../../scripts/marfa-server.js";
import { newStore } from "../../device/cli-adapter.js";
import { DAY_MS, runJob } from "../../utils/moved-clock.js";
import {
  copySteps,
  expired,
  made,
  note,
  put,
  queue,
  sent,
  serverRows,
  serverSteps,
  steps,
  TIMEOUT,
  title,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

async function edit(w: World, id: string, to: string): Promise<void> {
  const held = value(await w.device.get(id));
  value(
    await w.device.update(id, {
      properties: { title: to },
      version: held.version,
    }),
  );
}

async function shownEdit(w: World, id: string, to: string): Promise<void> {
  await edit(w, id, to);
  await sent(w.device);
  value(await w.device.catchUp());
}

/** What waits in the queue, with the title or the weight each write carries. */
async function waiting(w: World): Promise<unknown[]> {
  return (await queue(w.device)).map((write) => {
    const { properties } = write.body as {
      properties?: { title?: unknown; weight?: unknown };
    };
    return [
      write.kind,
      write.verdict,
      write.reason,
      properties?.title ?? properties?.weight,
    ];
  });
}

async function hydratedAfterRestore(w: World): Promise<void> {
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
  value(await w.device.hydrate(["core.note"], "library"));
}

/** `each edit caught up` is the witness: its catch-ups set nothing aside. */
const STARTS = [
  "each edit caught up",
  "two edits sent before a catch-up",
  "an edit merged over another client's change",
  "an item made and edited before a catch-up",
] as const;

const FOLLOWED =
  "an edit merged over another client's change, taken by a held stream";

/** An item at version 3, titled `third`, whose every write from this device the stream has shown. */
async function begun(
  w: World,
  how: (typeof STARTS)[number] | typeof FOLLOWED,
): Promise<{ id: string; early: string }> {
  if (how === "an item made and edited before a catch-up") {
    const early = await w.image();
    const id = await made(w.device, "first");
    await edit(w, id, "second");
    await shownEdit(w, id, "third");
    return { id, early };
  }
  const { id } = await note(w.client(), "first");
  value(await w.device.catchUp());
  const early = await w.image();
  if (how.startsWith("an edit merged")) {
    const theirs = await w.client().updateItem(id, {
      version: 1,
      properties: { body: "theirs" },
    } as never);
    expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
  } else if (how === "each edit caught up") {
    await shownEdit(w, id, "second");
  } else {
    await edit(w, id, "second");
  }
  if (how === FOLLOWED) {
    await edit(w, id, "third");
    await sent(w.device);
    value(await w.device.follow(3));
  } else {
    await shownEdit(w, id, "third");
  }
  expect(value(await w.device.get(id)).version).toBe(3);
  return { id, early };
}

describe("a row a catch-up set aside for a write the server has since shown", () => {
  it.each([...STARTS, FOLLOWED] as const)(
    "keeps the newest edit after a restore to a backup taken later than %s",
    async (how) => {
      const w = await world("shown-later");
      const { id } = await begun(w, how);
      await shownEdit(w, id, "fourth");
      const image = await w.image();
      await shownEdit(w, id, "the newest");

      await w.restore(image);
      expect(await title(w.client(), id)).toBe("fourth");
      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        ["update_item", "blocked", "server_restored", "the newest"],
      ]);
      expect(value(await w.device.get(id)).properties.title).toBe("the newest");
    },
    TIMEOUT,
  );

  it.each(STARTS)(
    "keeps the newest edit after a restore to a backup taken earlier than %s",
    async (how) => {
      const w = await world("shown-earlier");
      const { id, early } = await begun(w, how);
      await shownEdit(w, id, "the newest");

      await w.restore(early);
      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        [
          how.startsWith("an item made") ? "create_item" : "update_item",
          "blocked",
          "server_restored",
          "the newest",
        ],
      ]);
      expect(value(await w.device.get(id)).properties.title).toBe("the newest");
    },
    TIMEOUT,
  );

  it.each(STARTS)(
    "queues nothing of an item another client purged after %s, with no restore",
    async (how) => {
      const w = await world("shown-purged");
      const { id } = await begun(w, how);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      const purged = await w.client().purgeItem(id);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
      value(await w.device.catchUp());

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await waiting(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(STARTS)(
    "shows the current version and queues nothing once the server thins the history after %s, with no restore",
    async (how) => {
      const w = await world("shown-thinned");
      const { id } = await begun(w, how);
      for (const to of ["fourth", "fifth", "the newest"])
        await shownEdit(w, id, to);
      await advanceClock(w.original.stateDir, 40 * DAY_MS);
      await runJob(w.original, "version-thinning", AbortSignal.timeout(30_000));
      const kept = await w.client().getVersions(id);
      expect(kept.data.data.map((one) => one.version)).not.toContain(3);

      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await waiting(w)).toEqual([]);
      expect(value(await w.device.get(id)).properties.title).toBe("the newest");
    },
    TIMEOUT,
  );

  it(
    "keeps the newest weight of an edge moved twice before a catch-up, and nothing of one another client then deleted",
    async () => {
      const w = await world("shown-edge");
      const from = await note(w.client(), "from");
      const edges: string[] = [];
      for (const target of ["kept", "deleted"]) {
        const to = await note(w.client(), target);
        const linked = await w.client().createEdge({
          from_id: from.id,
          to_id: to.id,
          edge_type: "references",
          properties: { weight: 1 },
        });
        expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
        edges.push(linked.data.edge.id);
      }
      const [kept, deleted] = edges as [string, string];
      value(await w.device.catchUp());
      const weigh = async (id: string, weight: number): Promise<void> => {
        const { version } = value(await w.device.edge(id));
        value(
          await w.device.updateEdge(id, { properties: { weight }, version }),
        );
      };
      for (const id of [kept, deleted])
        for (const weight of [2, 3]) await weigh(id, weight);
      await sent(w.device);
      value(await w.device.catchUp());

      expect((await w.client().deleteEdge(deleted)).ok).toBe(true);
      value(await w.device.catchUp());
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      expect(await waiting(w)).toEqual([]);

      const caughtUp = async (weight: number): Promise<void> => {
        await weigh(kept, weight);
        await sent(w.device);
        value(await w.device.catchUp());
      };
      for (const weight of [4, 5]) await weigh(kept, weight);
      await sent(w.device);
      value(await w.device.catchUp());
      await caughtUp(6);
      const image = await w.image();
      await caughtUp(7);
      await w.restore(image);
      await hydratedAfterRestore(w);
      expect(await waiting(w)).toEqual([
        ["update_edge", "blocked", "server_restored", 7],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit no event showed, where the catch-up that lets go of another item's row finds the restore",
    async () => {
      const w = await world("shown-unshown");
      const { id } = await note(w.client(), "first");
      const other = await note(w.client(), "first");
      value(await w.device.catchUp());
      const theirs = await w.client().updateItem(id, {
        version: 1,
        properties: { body: "theirs" },
      } as never);
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      await edit(w, id, "in the backup");
      for (const to of ["second", "third"]) await edit(w, other.id, to);
      await sent(w.device);
      const image = await w.image();
      await edit(w, id, "since the backup");
      await sent(w.device);

      await w.restore(image);
      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        ["update_item", "blocked", "server_restored", "since the backup"],
      ]);
      expect(value(await w.device.get(id)).properties.title).toBe(
        "since the backup",
      );
      expect(value(await w.device.get(other.id)).properties.title).toBe(
        "third",
      );
    },
    TIMEOUT,
  );
});

/** Edits an item twice with no catch-up, and then has another client act on it. */
async function unshownEdits(
  w: World,
  id: string,
  between: () => Promise<void> = async () => {},
): Promise<void> {
  await edit(w, id, "second");
  await sent(w.device);
  await between();
  await edit(w, id, "the newest");
  await sent(w.device);
}

async function purgedThere(w: World, id: string): Promise<void> {
  expect((await w.client().deleteItem(id)).ok).toBe(true);
  const purged = await w.client().purgeItem(id);
  expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
}

async function retitledThere(
  w: World,
  id: string,
  versions: number[],
): Promise<void> {
  for (const version of versions) {
    const written = await w.client().updateItem(id, {
      version,
      properties: { title: `theirs ${String(version)}` },
    } as never);
    expect(written.ok, JSON.stringify(written.error)).toBe(true);
  }
}

describe("edits no event showed, of a row another client then removed", () => {
  it.each([
    "at the version backed up",
    "past this device's version",
    "at the first edit's version, which the backup holds",
    "never, the witness",
  ] as const)(
    "keeps the newest edit of an item purged on a restored server %s",
    async (purged) => {
      const w = await world("unshown-purged");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      let image = await w.image();
      await unshownEdits(w, id, async () => {
        if (purged.startsWith("at the first edit")) image = await w.image();
      });
      await w.restore(image);
      if (purged.startsWith("past")) await retitledThere(w, id, [1, 2, 3]);
      if (!purged.startsWith("never")) await purgedThere(w, id);

      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        [
          purged.startsWith("never") ? "update_item" : "create_item",
          "blocked",
          "server_restored",
          "the newest",
        ],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps the newest weight of an edge deleted on a restored server",
    async () => {
      const w = await world("unshown-edge");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const linked = await w.client().createEdge({
        from_id: from.id,
        to_id: to.id,
        edge_type: "references",
        properties: { weight: 1 },
      });
      const id = linked.data.edge.id;
      value(await w.device.catchUp());
      const image = await w.image();
      for (const weight of [2, 3]) {
        const { version } = value(await w.device.edge(id));
        value(
          await w.device.updateEdge(id, { properties: { weight }, version }),
        );
      }
      await sent(w.device);
      await w.restore(image);
      expect((await w.client().deleteEdge(id)).ok).toBe(true);

      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        ["create_edge", "blocked", "server_restored", 3],
      ]);
    },
    TIMEOUT,
  );

  it.each(["moved to the bin", "purged", "changed and then purged"] as const)(
    "takes the edits as shown and queues nothing of an item another client %s, with no restore",
    async (how) => {
      const w = await world("unshown-ordinary");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      await unshownEdits(w, id);
      if (how.startsWith("changed")) await retitledThere(w, id, [3, 4]);
      if (how === "moved to the bin")
        expect((await w.client().deleteItem(id)).ok).toBe(true);
      else await purgedThere(w, id);

      value(await w.device.catchUp());
      const asked = w.sent.length;
      value(await w.device.catchUp());
      // A write still unshown is read at each stream's head.
      expect(w.sent.slice(asked)).not.toContain(`GET /items/${id}`);
      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await waiting(w)).toEqual([]);
    },
    TIMEOUT,
  );
});

interface Refused {
  type: string;
  item: string;
  image: string;
  edited: string;
  changed: string;
}

/** One offline session: edits a row, retitles the item, then deletes a row another client changed, and what `behind` queues after. */
async function deleteRefused(
  w: World,
  label: string,
  behind: (item: string, edited: string) => Promise<void> = async () => {},
): Promise<Refused> {
  const [edited, changed] = [uuidv7(), uuidv7()] as [string, string];
  const { type, items } = await steps(w.client(), label, [
    [put(edited, 1), put(changed, 2)],
  ]);
  const item = items[0] ?? "";
  value(await w.device.hydrate([type], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  const image = await w.image();
  await patched(w, item, edited, 10);
  await edit(w, item, "Renamed");
  value(
    await w.device.writeRows(item, "steps", [{ op: "delete", id: changed }]),
  );
  await behind(item, edited);
  await theirs(w, item, changed, 20);
  const report = value(await w.device.drain());
  expect(
    report.verdicts
      .filter((one) => one.verdict === "refused")
      .map((one) => [one.kind, one.reason]),
  ).toEqual([["write_rows", "row_changed"]]);
  return { type, item, image, edited, changed };
}

async function patched(
  w: World,
  item: string,
  id: string,
  count: number,
): Promise<void> {
  value(
    await w.device.writeRows(item, "steps", [
      { op: "patch", id, values: { count } },
    ]),
  );
}

async function theirs(
  w: World,
  item: string,
  id: string,
  count: number,
): Promise<void> {
  const written = await w.client().writeRows(item, "steps", {
    operations: [{ op: "patch", id, values: { count } }],
  } as never);
  expect(written.ok, JSON.stringify(written.error)).toBe(true);
}

async function blocked(w: World): Promise<unknown[]> {
  return (await queue(w.device))
    .filter((write) => write.verdict === "blocked")
    .map((write) => [write.kind, write.reason]);
}

describe("a table one of whose rows a refused delete had the device read again", () => {
  it(
    "sends a row write queued behind the refused delete, and a later one at the next drain",
    async () => {
      const w = await world("refused-behind");
      const { item, edited, changed } = await deleteRefused(
        w,
        "refused-behind",
        (item, edited) => patched(w, item, edited, 11),
      );
      expect(await serverSteps(w.client(), item)).toEqual({
        [edited]: 11,
        [changed]: 20,
      });

      value(await w.device.catchUp());
      await patched(w, item, edited, 12);
      value(await w.device.drain());

      expect(await blocked(w)).toEqual([]);
      expect(await serverSteps(w.client(), item)).toEqual({
        [edited]: 12,
        [changed]: 20,
      });
    },
    TIMEOUT,
  );

  it(
    "queues nothing at a hydration after another client changed the row this device wrote, with no restore",
    async () => {
      const w = await world("refused-hydrated");
      const { type, item, edited, changed } = await deleteRefused(
        w,
        "refused-hydrated",
      );
      value(await w.device.catchUp());
      await theirs(w, item, edited, 50);

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await blocked(w)).toEqual([]);
      expect(await copySteps(w.device, item)).toEqual({
        [edited]: 50,
        [changed]: 20,
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the row this device wrote where the server is restored before an event shows the write",
    async () => {
      const w = await world("refused-restored");
      const { type, item, image, edited } = await deleteRefused(
        w,
        "refused-restored",
      );

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await blocked(w)).toContainEqual([
        "write_rows",
        "server_restored",
      ]);
      expect((await copySteps(w.device, item))[edited]).toBe(10);
      expect((await serverSteps(w.client(), item))[edited]).toBe(1);
    },
    TIMEOUT,
  );
});

/** A row this device put, shown by an event, whose table a hydration then dropped. */
async function droppedAfterShown(
  w: World,
  label: string,
): Promise<{ type: string; item: string; row: string; other: string }> {
  const [row, other] = [uuidv7(), uuidv7()] as [string, string];
  const { type, items } = await steps(w.client(), label, [[put(other, 0)]]);
  const item = items[0] ?? "";
  value(await w.device.hydrate([type], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  await putNoted(w, item, row, "mine");
  await sent(w.device);
  value(await w.device.catchUp());
  value(await w.device.hydrate([type, "core.note"], "library"));
  return { type, item, row, other };
}

async function putNoted(
  w: World,
  item: string,
  id: string,
  note: string,
): Promise<void> {
  value(
    await w.device.writeRows(item, "steps", [
      { op: "put", id, values: { count: 1, note } },
    ]),
  );
}

async function notedThere(w: World, item: string, id: string): Promise<void> {
  const written = await w.client().writeRows(item, "steps", {
    operations: [{ op: "patch", id, values: { note: "theirs" } }],
  } as never);
  expect(written.ok, JSON.stringify(written.error)).toBe(true);
}

describe("a row set aside, older than the one the copy holds", () => {
  it(
    "queues nothing where another client changed the row before this device's next patch, and sends the table's later writes, with no restore",
    async () => {
      const w = await world("aside-stale");
      const { type, item, row, other } = await droppedAfterShown(
        w,
        "aside-stale",
      );
      await notedThere(w, item, row);
      await patched(w, item, row, 30);
      await sent(w.device);
      value(await w.device.fillTables());

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await blocked(w)).toEqual([]);
      value(await w.device.catchUp());
      await patched(w, item, other, 7);
      await sent(w.device);
      expect(await queue(w.device)).toEqual([]);
      const held = await serverRows(w.client(), item);
      expect(held[row]?.values).toEqual({ count: 30, note: "theirs" });
      expect(held[other]?.values).toEqual({ count: 7 });
    },
    TIMEOUT,
  );

  it.each(["changed", "deleted"] as const)(
    "keeps a put no event showed, whose row a refused delete had the device read from a restored server, where another client then %s it",
    async (how) => {
      const w = await world("aside-replaced");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "aside-replaced", [
        [put(row, 0)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.image();
      await putNoted(w, item, row, "mine");
      // Its own `catchUp` would show the put, so the drain's stream is refused.
      w.answerInstead((method, path) =>
        path === "/events" && method === "GET"
          ? { status: 503, body: {} }
          : undefined,
      );
      await w.device.drain();
      await w.restore(image);
      value(
        await w.device.writeRows(item, "steps", [{ op: "delete", id: row }]),
      );
      await w.device.drain();
      w.answerInstead(() => undefined);
      expect((await copySteps(w.device, item))[row]).toBe(0);
      if (how === "changed") await notedThere(w, item, row);
      else {
        const gone = await w.client().writeRows(item, "steps", {
          operations: [{ op: "delete", id: row }],
        } as never);
        expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
      }

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      const kept = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(JSON.stringify(kept.map((write) => write.body))).toContain(
        '"mine"',
      );
    },
    TIMEOUT,
  );
});

/** Sends an edit of an item and answers whether the server took it as changing nothing. */
async function sentUnchanged(w: World, id: string): Promise<unknown> {
  let acknowledged: unknown;
  w.rewriteAnswers((method, path, body) => {
    if (method === "PATCH" && path === `/items/${id}`)
      ({ acknowledged } = body as { acknowledged?: unknown });
    return undefined;
  });
  await sent(w.device);
  w.rewriteAnswers(() => undefined);
  return acknowledged;
}

describe("a write the server answered as changing nothing", () => {
  it.each([
    "saved again as it was",
    "given the title another client gave it while this device was offline",
  ] as const)(
    "queues nothing of an item %s, which another client then changed and purged, with no restore",
    async (how) => {
      const w = await world("unchanged-ordinary");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      if (how === "saved again as it was") await edit(w, id, "first");
      else {
        await retitledThere(w, id, [1]);
        await edit(w, id, "theirs 1");
        value(await w.device.catchUp());
      }
      expect(await sentUnchanged(w, id)).toBe(true);
      const { version } = (await w.client().getItem(id)).data.item;
      await retitledThere(w, id, [version]);
      await purgedThere(w, id);

      expect(expired(await w.device.catchUp())).toBe("caught up");
      value(await w.device.hydrate(["core.note", "core.task"], "library"));

      expect(await waiting(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit no event showed, saved again as it was, where a restore lost both and another client purged the item",
    async () => {
      const w = await world("unchanged-restored");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await edit(w, id, "mine");
      await sent(w.device);
      await edit(w, id, "mine");
      expect(await sentUnchanged(w, id)).toBe(true);
      await w.restore(image);
      await purgedThere(w, id);

      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        ["create_item", "blocked", "server_restored", "mine"],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps a title saved as another client gave it, which this device had only read, where a restore lost it",
    async () => {
      const w = await world("unchanged-read");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await retitledThere(w, id, [1]);
      // A tag write has the device read the item again, ahead of its stream.
      value(await w.device.addTag(id, "read"));
      await sent(w.device);
      expect(value(await w.device.get(id)).version).toBe(2);
      await edit(w, id, "theirs 1");
      expect(await sentUnchanged(w, id)).toBe(true);
      await w.restore(image);

      await hydratedAfterRestore(w);

      expect(await waiting(w)).toEqual([
        ["update_item", "blocked", "server_restored", "theirs 1"],
        ["add_tag", "blocked", "server_restored", undefined],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps a row no event showed, put again as it was, where a restore lost it",
    async () => {
      const w = await world("unchanged-row");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "unchanged-row", [
        [put(row, 0)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const image = await w.image();
      for (let time = 0; time < 2; time += 1) {
        await patched(w, item, row, 7);
        await sent(w.device);
      }
      await w.restore(image);

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());

      expect(await blocked(w)).toEqual([["write_rows", "server_restored"]]);
      expect((await copySteps(w.device, item))[row]).toBe(7);
    },
    TIMEOUT,
  );
});

/** Loses the answer to each write `does` sends. */
async function answerLost(w: World, does: () => Promise<unknown>) {
  await does();
  w.loseAnswers((method, path) => method !== "GET" && path !== "/items/lookup");
  value(await w.device.drain());
  w.loseAnswers(() => false);
}

const refilled = async (w: World): Promise<void> => {
  value(await w.device.hydrate(["core.note"], "library"));
};

/** Sends a create under the natural key of an item another client made, and loses the answer. */
async function landed(w: World): Promise<string> {
  const theirs = await w.client().createItem({
    type: "core.note",
    tier: "library",
    properties: { title: "theirs" },
    source_id: "one",
  });
  expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
  const { id, source } = theirs.data.item;
  const queued = value(
    await w.device.create({
      type: "core.note",
      properties: { title: "mine" },
      source: source ?? "",
      sourceId: "one",
    }),
  );
  expect(queued.item_id).not.toBe(id);
  await answerLost(w, async () => {});
  expect(await title(w.client(), id)).toBe("mine");
  return id;
}

/** Loses the answer to what `does` queues, has a catch-up take its event, and expires the copy: another client moves a note to another folder, which changes the reach. */
async function takenThenExpired(
  w: World,
  does: () => Promise<unknown>,
): Promise<void> {
  const [one, other, filed] = [
    await note(w.client(), "one folder"),
    await note(w.client(), "another folder"),
    await note(w.client(), "filed"),
  ];
  const parent = await w.client().createEdge({
    from_id: one.id,
    to_id: filed.id,
    edge_type: "parent-of",
  });
  expect(parent.ok, JSON.stringify(parent.error)).toBe(true);
  await answerLost(w, does);
  value(await w.device.catchUp());
  const moved = await w.client().updateEdge(parent.data.edge.id, {
    properties: {},
    version: 1,
    from_id: other.id,
  });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
}

/** Each has this device write to an item or link, a hydration fill the copy past the write's event, and another client change or remove what was written. */
const PASSED: Record<string, (w: World, id: string) => Promise<void>> = {
  "an edit of an item another client then changed and moved to the bin": async (
    w,
    id,
  ) => {
    await edit(w, id, "mine");
    await sent(w.device);
    await retitledThere(w, id, [2]);
    expect((await w.client().deleteItem(id)).ok).toBe(true);
    await refilled(w);
  },
  "an edit answered after the hydration, of an item this device then edited and moved to the bin":
    async (w, id) => {
      await answerLost(w, () => edit(w, id, "mine"));
      await refilled(w);
      await edit(w, id, "mine again");
      value(await w.device.deleteItem(id));
      await sent(w.device);
    },
  "an edit answered after the hydration, of an item another client then changed and moved to the bin":
    async (w, id) => {
      await answerLost(w, () => edit(w, id, "mine"));
      await refilled(w);
      await retitledThere(w, id, [2]);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      await sent(w.device);
    },
  "a create answered after the hydration, that landed on another client's item, which that client then changed and moved to the bin":
    async (w) => {
      const id = await landed(w);
      await refilled(w);
      await retitledThere(w, id, [2]);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      await sent(w.device);
    },
  "an edit of a link whose event came before the copy expired and whose answer came after the hydration, which another client then changed":
    async (w, id) => {
      const link = await w.client().createEdge({
        from_id: id,
        to_id: (await note(w.client(), "to")).id,
        edge_type: "references",
      });
      expect(link.ok, JSON.stringify(link.error)).toBe(true);
      const edge = link.data.edge.id;
      value(await w.device.catchUp());
      const weighed = { properties: { weight: 1 }, version: 1 };
      await takenThenExpired(w, () => w.device.updateEdge(edge, weighed));
      await refilled(w);
      const theirs = await w
        .client()
        .updateEdge(edge, { properties: { weight: 2 }, version: 2 });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      await sent(w.device);
    },
  "an edit whose event came before the copy expired and whose answer came after the hydration, of an item another client then changed and moved to the bin":
    async (w, id) => {
      await takenThenExpired(w, () => edit(w, id, "mine"));
      await refilled(w);
      await retitledThere(w, id, [2]);
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      await sent(w.device);
    },
};

const PASSES = Object.keys(PASSED);

describe("a write whose event a hydration passes before a catch-up takes it", () => {
  it.each(PASSES)(
    "queues nothing of %s, with no restore",
    async (how) => {
      const w = await world("passed");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());

      await PASSED[how]?.(w, id);

      expect(expired(await w.device.catchUp())).toBe("caught up");
      await refilled(w);
      expect(await waiting(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps the edit where the hydration ended at any of its requests, a restore then lost it and another client changed the item",
    async () => {
      const w = await world("passed-ended");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await edit(w, id, "mine");
      await sent(w.device);
      const ended = (requests: number) => {
        const store = newStore("passed-ended");
        cpSync(dirname(w.device.store), dirname(store), { recursive: true });
        const from = w.sent.length;
        w.answerInstead(() =>
          w.sent.length - from > requests
            ? { status: 503, body: {} }
            : undefined,
        );
        return w.device.reopen({ store });
      };
      const copies = [];
      for (let requests = 0; ; requests += 1) {
        const copy = ended(requests);
        if ((await copy.hydrate(["core.note"], "library")).ok) break;
        copies.push(copy);
      }
      w.answerInstead(() => undefined);
      expect(copies.length).toBeGreaterThan(5);

      await w.restore(image);
      await retitledThere(w, id, [1]);

      for (const [requests, copy] of copies.entries()) {
        if (!(await copy.catchUp()).ok)
          value(await copy.hydrate(["core.note"], "library"));
        expect(
          (await queue(copy)).map((write) => [write.kind, write.reason]),
          `ended after ${String(requests)} requests`,
        ).toEqual([["update_item", "server_restored"]]);
      }
    },
    TIMEOUT,
  );
});

describe("a row written between a hydration and the fill of its table", () => {
  async function held(w: World, rows: string[], label: string) {
    const operations = rows.map((row) => put(row, 1));
    const { type, items } = await steps(w.client(), label, [operations]);
    const item = items[0] ?? "";
    value(await w.device.hydrate([type], "library"));
    value(await w.device.holdTable(type, "steps"));
    value(await w.device.catchUp());
    const page = `GET /items/${item}/tables/steps/rows`;
    const pages = () => w.sent.filter((line) => line === page).length;
    /** Hydrates, does `between` and fills the table; where `refuses`, the server refuses the cursor of the second page. */
    const again = async (
      refuses: boolean,
      between = async () => {},
    ): Promise<void> => {
      value(await w.device.hydrate([type], "library"));
      await between();
      w.sent.length = 0;
      w.rewriteAnswers((method, path, body) =>
        refuses && pages() === 1 && `${method} ${path}` === page
          ? { ...(body as object), next_cursor: "refused" }
          : undefined,
      );
      value(await w.device.fillTables());
      expect(pages()).toBe(refuses ? 3 : 1);
    };
    return { item, again };
  }

  it.each(["takes", "refuses"])(
    "queues nothing where another client changed it before the fill and the server %s the cursor of a page, with no restore",
    async (how) => {
      const w = await world("between-fill");
      const row = uuidv7();
      const { item, again } = await held(w, [row], "between-fill");

      await again(how === "refuses", async () => {
        await patched(w, item, row, 100);
        await sent(w.device);
        await theirs(w, item, row, 50);
      });

      expect(expired(await w.device.catchUp())).toBe("caught up");
      expect(await blocked(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(["takes", "refuses"])(
    "keeps a patch and a delete once where a restore lost them before the fill and the server %s the cursor of a page",
    async (how) => {
      const w = await world("between-restored");
      const [row, deleted] = [uuidv7(), uuidv7()];
      const { item, again } = await held(w, [row, deleted], "between-restored");
      const image = await w.image();
      await again(how === "refuses", async () => {
        await patched(w, item, row, 100);
        value(
          await w.device.writeRows(item, "steps", [
            { op: "delete", id: deleted },
          ]),
        );
        await sent(w.device);
        await w.restore(image);
        await theirs(w, item, row, 50);
      });

      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      await again(false);

      expect(
        (await queue(w.device)).flatMap(({ reason, body }) =>
          (body as { operations: { op: string; id: string }[] }).operations.map(
            ({ op, id }) => [reason, op, id],
          ),
        ),
      ).toEqual([
        ["server_restored", "patch", row],
        ["server_restored", "delete", deleted],
      ]);
    },
    TIMEOUT,
  );
});

it(
  "lets go of a row and a table an earlier release left set aside at the next catch-up, and sends the row write they held",
  async () => {
    const w = await world("shown-left");
    const { id } = await note(w.client(), "first");
    const row = uuidv7();
    const { type, items } = await steps(w.client(), "shown-left", [
      [put(row, 1)],
    ]);
    const item = items[0] ?? "";
    value(await w.device.hydrate(["core.note", type], "library"));
    value(await w.device.holdTable(type, "steps"));
    value(await w.device.catchUp());
    const early = value(await w.device.get(id));
    await shownEdit(w, id, "second");
    const db = new DatabaseSync(w.device.store);
    try {
      db.prepare(
        "INSERT INTO held_back (subject, id, row) VALUES ('item', ?, ?)",
      ).run(id, JSON.stringify(early));
      db.prepare(
        "INSERT INTO held_tables (item_id, name, restored) VALUES (?, 'steps', 0)",
      ).run(item);
    } finally {
      db.close();
    }
    await patched(w, item, row, 2);
    value(await w.device.drain());
    // The witness: the table left set aside holds the write.
    expect(await blocked(w)).toEqual([["write_rows", "awaiting_dependency"]]);

    value(await w.device.catchUp());
    value(await w.device.drain());

    expect(await serverSteps(w.client(), item)).toEqual({ [row]: 2 });
    expect(await blocked(w)).toEqual([]);
    expect((await w.client().deleteItem(id)).ok).toBe(true);
    expect((await w.client().purgeItem(id)).ok).toBe(true);
    value(await w.device.catchUp());
    value(await w.device.hydrate(["core.note", "core.task", type], "library"));
    expect(await blocked(w)).toEqual([]);
  },
  TIMEOUT,
);

it(
  "lets go of an item and a link another client removed once the edits a refill kept them for are refused, with no restore",
  async () => {
    const w = await world("refilled-gone");
    const [from, to, gone] = [
      await note(w.client(), "from"),
      await note(w.client(), "to"),
      await note(w.client(), "gone"),
    ];
    const linked = await w.client().createEdge({
      from_id: from.id,
      to_id: to.id,
      edge_type: "references",
      properties: { weight: 1 },
    });
    expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
    const edge = linked.data.edge.id;
    value(await w.device.catchUp());
    await edit(w, gone.id, "mine");
    value(
      await w.device.updateEdge(edge, {
        properties: { weight: 2 },
        version: 1,
      }),
    );
    await purgedThere(w, gone.id);
    expect((await w.client().deleteEdge(edge)).ok).toBe(true);

    expect(value(await w.device.refill()).in_place).toBe(true);
    // The witness: the refill kept both for the edits that wait.
    expect(value(await w.device.get(gone.id)).properties.title).toBe("mine");
    value(await w.device.edge(edge));

    const drained = value(await w.device.drain());
    expect(drained.verdicts.map((one) => [one.verdict, one.reason])).toEqual([
      ["refused", "item_not_found"],
      ["refused", "edge_not_found"],
    ]);
    const caught = await w.device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect((await w.device.get(gone.id)).ok).toBe(false);
    expect((await w.device.edge(edge)).ok).toBe(false);
    expect((await queue(w.device)).map((write) => write.verdict)).toEqual([
      "refused",
      "refused",
    ]);
  },
  TIMEOUT,
);
