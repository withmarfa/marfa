import { describe, expect, it } from "vitest";
import {
  note,
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

interface Link {
  id: string;
  version: number;
  properties: Record<string, unknown>;
}

async function linked(w: World, from: string, to: string, type: string) {
  const made = await w.client().createEdge({
    from_id: from,
    to_id: to,
    edge_type: type,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.edge.id;
}

async function link(w: World, id: string): Promise<Link> {
  return (await w.client().getEdge(id)).data.edge as unknown as Link;
}

// Another client's change, made on what the server holds now.
async function theirs(w: World, id: string, to: Record<string, unknown>) {
  const { version } = (await w.client().getItem(id)).data.item;
  const changed = await w.client().updateItem(id, { version, properties: to });
  expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
}

async function theirLink(w: World, id: string, to: Record<string, unknown>) {
  const { version } = await link(w, id);
  const changed = await w.client().updateEdge(id, { version, properties: to });
  expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
}

async function edit(w: World, id: string, properties: Record<string, unknown>) {
  const { version } = value(await w.device.get(id));
  value(await w.device.update(id, { version, properties }));
}

async function editLink(
  w: World,
  id: string,
  to: { properties?: Record<string, unknown>; from_id?: string },
) {
  const { version } = value(await w.device.edge(id));
  value(await w.device.updateEdge(id, { properties: {}, version, ...to }));
}

// The write is answered and not read back, as where the connection ends once it is.
async function answered(w: World): Promise<string | null | undefined> {
  w.answerInstead((method, path) =>
    method === "GET" && path !== "/" ? { status: 503, body: {} } : undefined,
  );
  await w.device.drain();
  w.answerInstead(() => undefined);
  return (await queue(w.device)).at(-1)?.verdict;
}

async function filled(w: World, types = ["core.note"]): Promise<void> {
  value(await w.device.hydrate(types, "library"));
  for (let tries = 0; !(await w.device.catchUp()).ok; tries += 1) {
    expect(tries, "the device never caught up").toBeLessThan(3);
    value(await w.device.hydrate(types, "library"));
  }
}

async function offered(w: World): Promise<unknown[]> {
  const kept = (await queue(w.device)).filter(
    (write) => write.reason === "server_restored",
  );
  return kept.map((write) => [
    write.kind,
    (write.body as { properties: unknown }).properties,
  ]);
}

async function released(w: World): Promise<void> {
  value(await w.device.release({ reason: "server_restored" }));
  await w.device.drain();
  await filled(w);
  const left = (await queue(w.device)).filter(
    (write) => write.verdict === "blocked" || write.verdict === "refused",
  );
  expect(left).toEqual([]);
}

describe("an answered write the copy never read back", () => {
  it.each([
    ["with the same slice", ["core.note"]],
    ["with another slice", ["core.note", "core.task"]],
  ])(
    "keeps an edit the server lost where another client edited the item since, filled again %s",
    async (_, types) => {
      const w = await world("answer-lost");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await theirs(w, id, { body: "theirs" });
      await filled(w, types);
      expect(await offered(w)).toEqual([
        ["update_item", { title: "mine", body: "theirs" }],
      ]);
      await released(w);
      expect((await w.client().getItem(id)).data.item.properties).toMatchObject(
        { title: "mine", body: "theirs" },
      );
    },
    TIMEOUT,
  );

  it.each([
    ["an item", "the same slice", ["core.note"]],
    ["an item", "another slice", ["core.note", "core.task"]],
    ["a link", "the same slice", ["core.note"]],
    ["a link", "another slice", ["core.note", "core.task"]],
    ["a link, in a log it can't read whole,", "the same slice", ["core.note"]],
  ])(
    "keeps nothing of an edit of %s the server still holds that another client changed since, filled again with %s",
    async (what, _, types) => {
      const w = await world("answer-held");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      if (what === "an item") await edit(w, a, { title: "mine" });
      else await editLink(w, edge, { properties: { weight: 2 } });
      expect(await answered(w)).toBe("accepted");
      if (what === "an item") await theirs(w, a, { title: "theirs" });
      else await theirLink(w, edge, { weight: 3 });
      if (what.includes("can't read")) w.spoilEvents("edge.updated");
      await filled(w, types);
      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "lays nothing of an edit of a link over what the person wrote there since, where a second restore lost both",
    async () => {
      const w = await world("answer-written-over");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const again = await w.original.image();
      await editLink(w, edge, { properties: { weight: 2, note: "mine" } });
      value(await w.device.drain());
      value(await w.device.forget());
      await w.restore(image);
      await filled(w);
      await editLink(w, edge, { properties: { weight: 3 } });
      value(await w.device.drain());
      expect((await queue(w.device)).at(-1)?.verdict).toBe("accepted");
      await w.restore(again);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["update_edge", { weight: 2, note: "mine" }],
        ["update_edge", { weight: 3, note: "mine" }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit of a link the log had shown, where the copy then took another client's at the same version",
    async () => {
      const w = await world("answer-shown");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await editLink(w, edge, { properties: { weight: 2 } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(image);
      await theirLink(w, edge, { note: "theirs" });
      await editLink(w, edge, { properties: { weight: 3 } });
      await w.device.drain();
      await filled(w);
      expect(await offered(w)).toEqual([
        ["update_edge", { note: "theirs", weight: 2 }],
      ]);
    },
    TIMEOUT,
  );

  it.each(["moves another link", "changes an item's type"])(
    "keeps an edit of a link the server lost where the same drain %s",
    async (how) => {
      const w = await world("answer-expired");
      const [p, q, c, d] = [
        (await note(w.client(), "p")).id,
        (await note(w.client(), "q")).id,
        (await note(w.client(), "c")).id,
        (await note(w.client(), "d")).id,
      ];
      const moved = await linked(w, p, c, "parent-of");
      const edited = await linked(w, c, d, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      if (how === "moves another link")
        await editLink(w, moved, { from_id: q });
      else {
        const { version } = value(await w.device.get(q));
        const properties = { title: "q" };
        value(
          await w.device.update(q, { type: "core.task", properties, version }),
        );
      }
      await editLink(w, edited, { properties: { weight: 5 } });
      const ended = await w.device.drain();
      expect(ended.ok ? "drained" : ended.refusal.code).toBe("copy_expired");
      value(await w.device.forget());
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toContainEqual(["update_edge", { weight: 5 }]);
      await released(w);
      expect((await link(w, edited)).properties).toEqual({ weight: 5 });
    },
    TIMEOUT,
  );

  it(
    "makes again the conflicted copy the server had kept an edit as, beside a later edit of the item",
    async () => {
      const w = await world("answer-copy-lost");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      await theirs(w, id, { body: "theirs" });
      const image = await w.original.image();
      await edit(w, id, { body: "mine" });
      await edit(w, id, { title: "second" });
      await w.device.drain();
      const answers = await queue(w.device);
      expect(answers.map((write) => write.verdict)).toEqual([
        "conflicted",
        "accepted",
      ]);
      const copy = answers[0]?.conflicted_copy_id ?? "";
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["create_item", { title: "first", body: "mine" }],
        ["add_tag", undefined],
        ["update_item", { title: "second", body: "theirs" }],
      ]);
      await released(w);
      const { item, metadata } = (await w.client().getItem(copy)).data;
      expect(item.properties).toEqual({ title: "first", body: "mine" });
      expect(metadata.tags).toEqual(["conflicted-copy"]);
    },
    TIMEOUT,
  );

  it(
    "makes again a note the person took out of the bin, where the copy had not read that back",
    async () => {
      const w = await world("answer-unbinned");
      const image = await w.original.image();
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.restoreItem(id));
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", { title: "first" }]]);
    },
    TIMEOUT,
  );

  it(
    "withdraws a released edit that waits for its note to come out of the bin",
    async () => {
      const w = await world("answer-withdrawn");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      value(await w.device.drain());
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.restoreItem(id));
      value(await w.device.drain());
      value(await w.device.catchUp());
      await edit(w, id, { title: "mine" });
      expect(await answered(w)).toBe("accepted");
      value(await w.device.forget());
      await w.restore(image);
      await filled(w);
      expect((await offered(w)).at(-1)).toEqual([
        "update_item",
        { title: "mine" },
      ]);
      const kept = (await queue(w.device)).at(-1)?.id ?? "";
      value(await w.device.release({ id: kept }));
      value(await w.device.drain());
      expect((await queue(w.device)).at(-1)?.reason).toBe(
        "awaiting_dependency",
      );
      expect(value(await w.device.withdraw(kept))).toEqual([kept]);
    },
    TIMEOUT,
  );

  it(
    "lays only its own field of a link over the newer text of another client",
    async () => {
      const w = await world("answer-newer-text");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await theirLink(w, edge, { note: "older" });
      value(await w.device.catchUp());
      await editLink(w, edge, { properties: { weight: 5 } });
      value(await w.device.drain());
      value(await w.device.forget());
      await w.restore(image);
      await theirLink(w, edge, { note: "newer" });
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["update_edge", { note: "newer", weight: 5 }],
      ]);
      await released(w);
      expect((await link(w, edge)).properties).toEqual({
        note: "newer",
        weight: 5,
      });
    },
    TIMEOUT,
  );

  it.each(["it", "the note it was at"])(
    "keeps nothing of a lost link where the person then removed %s",
    async (what) => {
      const w = await world("answer-link-removed");
      const a = (await note(w.client(), "a")).id;
      value(await w.device.catchUp());
      const image = await w.original.image();
      const b = value(
        await w.device.create({
          type: "core.note",
          tier: "library",
          properties: { title: "b" },
        }),
      ).item_id;
      const made = value(
        await w.device.createEdge({
          source: a,
          target: b ?? "",
          type: "references",
        }),
      );
      value(await w.device.drain());
      await w.restore(image);
      value(
        what === "it"
          ? await w.device.deleteEdge(made.edge_id ?? "")
          : await w.device.deleteItem(b ?? ""),
      );
      const undone = value(await w.device.drain()).verdicts.at(-1);
      expect([undone?.verdict, undone?.reason]).toEqual([
        "refused",
        what === "it" ? "edge_not_found" : "item_not_found",
      ]);
      await filled(w);
      expect(await offered(w)).toEqual(
        what === "it" ? [["create_item", { title: "b" }]] : [],
      );
    },
    TIMEOUT,
  );
});
