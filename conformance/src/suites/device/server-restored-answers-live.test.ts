import { mkdirSync, readdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { advanceClock } from "../../../scripts/marfa-server.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import {
  ageLogPast,
  made,
  note,
  parentOf,
  queue,
  sent,
  TIMEOUT,
  value,
  world,
  writesTo,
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

// A create under a source key of the device's own, which lands on the item that has the key already.
async function keyed(
  w: World,
  properties: Record<string, unknown>,
  tags: string[] = [],
  type = "core.note",
) {
  const source = (await w.client().getCurrentKey()).data.source ?? "";
  value(
    await w.device.create({
      type,
      tier: "library",
      properties,
      tags,
      source,
      sourceId: "one",
    }),
  );
}

async function editLink(
  w: World,
  id: string,
  to: { properties: Record<string, unknown> },
) {
  const { version } = value(await w.device.edge(id));
  value(await w.device.updateEdge(id, { version, ...to }));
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
      expect(await offered(w)).toEqual([["update_item", { title: "mine" }]]);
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
        ["update_edge", { weight: 3 }],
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
      await editLink(w, edge, { properties: { note: "next" } });
      await w.device.drain();
      await filled(w);
      expect(await offered(w)).toEqual([["update_edge", { weight: 2 }]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit of a link the server lost, where the copy had not read it back",
    async () => {
      const w = await world("answer-link");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await editLink(w, edge, { properties: { weight: 5 } });
      expect(await answered(w)).toBe("accepted");
      value(await w.device.forget());
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([["update_edge", { weight: 5 }]]);
      await released(w);
      expect((await link(w, edge)).properties).toEqual({ weight: 5 });
    },
    TIMEOUT,
  );

  it.for([
    "",
    ", where the log aged past the copy's cursor before any event of it",
  ])(
    "makes again the conflicted copy the server had kept an edit as, beside a later edit of the item%s",
    { timeout: TIMEOUT },
    async (aged, { signal }) => {
      const w = await world("answer-copy-lost");
      const { id } = await note(w.client(), "first");
      const { cursor } = value(await w.device.catchUp());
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
      if (aged !== "") await ageLogPast(w, image, cursor, signal);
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
      expect(await offered(w)).toEqual([["update_edge", { weight: 5 }]]);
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

  it(
    "puts back only what a link lost, where the person changed another field of it since",
    async () => {
      const w = await world("answer-link-lost-only");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      await theirLink(w, edge, { note: "first" });
      value(await w.device.catchUp());
      const image = await w.original.image();
      await editLink(w, edge, { properties: { weight: 2 } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([["update_edge", { weight: 2 }]]);
      await editLink(w, edge, { properties: { note: "second" } });
      value(await w.device.drain());
      const [kept] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      // The first release finds the edge changed, and the next names it as it is.
      for (let release = 1; release <= 2; release += 1) {
        value(await w.device.release({ id: kept?.id ?? "" }));
        value(await w.device.drain());
      }
      expect((await link(w, edge)).properties).toEqual({
        note: "second",
        weight: 2,
      });
    },
    TIMEOUT,
  );

  it.each(["still holds", "went back to before the last of"])(
    "lays nothing of a link's edit that another client had written over, where the server %s them",
    async (how) => {
      const w = await world("answer-link-over");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      await editLink(w, edge, { properties: { weight: 2 } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await theirLink(w, edge, { weight: 3 });
      value(await w.device.catchUp());
      const before = await w.original.image();
      await editLink(w, edge, { properties: { note: "mine" } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      const after = await w.original.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(how === "still holds" ? after : before);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["create_item", { title: "lost" }],
        ...(how === "still holds" ? [] : [["update_edge", { note: "mine" }]]),
      ]);
    },
    TIMEOUT,
  );

  it(
    "makes no conflicted copy again that was deleted for good before the restore",
    async () => {
      const w = await world("answer-copy-purged");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      await theirs(w, id, { body: "theirs" });
      await edit(w, id, { body: "mine" });
      value(await w.device.drain());
      const copy = (await queue(w.device)).at(-1)?.conflicted_copy_id ?? "";
      expect((await w.client().getItem(copy)).ok).toBe(true);
      value(await w.device.catchUp());
      expect((await w.client().deleteItem(copy)).ok).toBe(true);
      expect((await w.client().purgeItem(copy)).ok).toBe(true);
      value(await w.device.catchUp());
      const image = await w.original.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(image);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", { title: "lost" }]]);
    },
    TIMEOUT,
  );

  it(
    "makes no conflicted copy again that this device deleted for good, where the copy had not read that back",
    async () => {
      const w = await world("answer-copy-purged-here");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      await theirs(w, id, { body: "theirs" });
      const image = await w.original.image();
      await edit(w, id, { body: "mine" });
      value(await w.device.drain());
      const copy = (await queue(w.device)).at(-1)?.conflicted_copy_id ?? "";
      value(await w.device.catchUp());
      value(await w.device.deleteItem(copy));
      value(await w.device.drain());
      value(await w.device.purgeItem(copy));
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(["nothing", "an edit", "a tag"])(
    "makes no note again that the person binned after %s, where the copy had not read that back",
    async (before) => {
      const w = await world("answer-binned");
      // Ahead of the device's clock by more than the test takes.
      await advanceClock(w.original.stateDir, 5 * 60_000);
      const image = await w.original.image();
      const kept = (await note(w.client(), "kept")).id;
      const { id } = await note(w.client(), "binned");
      value(await w.device.catchUp());
      if (before === "an edit") await edit(w, id, { title: "mine" });
      if (before === "a tag") value(await w.device.addTag(id, "mine"));
      value(await w.device.deleteItem(id));
      // Each write before it is read back, and the move to the bin is not.
      w.answerInstead((method) =>
        method === "GET" && w.sent.includes(`DELETE /items/${id}`)
          ? { status: 503, body: {} }
          : undefined,
      );
      await w.device.drain();
      w.answerInstead(() => undefined);
      expect((await queue(w.device)).at(-1)?.verdict).toBe("accepted");
      await w.restore(image);
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => write.item_id)).toEqual([kept]);
    },
    TIMEOUT,
  );

  it(
    "keeps what the person typed since where the copy of a first lost edit lands ahead of a second one, which is released after",
    async () => {
      const w = await world("answer-behind-copy");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "second" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      const again = await w.image();
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      await edit(w, id, { title: "third" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.release({ reason: "server_restored" }));
      w.answerInstead((method, path) =>
        method === "POST" && path === "/items"
          ? { status: 503, body: {} }
          : undefined,
      );
      await w.device.drain();
      w.answerInstead(() => undefined);
      await w.restore(again);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      value(await w.device.drain());
      expect(await offered(w)).toEqual([["update_item", { title: "third" }]]);
      await edit(w, id, { title: "fourth" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await released(w);
      const held = value(await w.device.list()).map((item) => [
        item.id === id,
        item.properties.title,
      ]);
      expect(held.sort()).toEqual([
        [false, "second"],
        [false, "third"],
        [true, "fourth"],
      ]);
    },
    TIMEOUT,
  );

  it(
    "offers an edit of a link the server still held when it offered a later one back, once another restore loses both",
    async () => {
      const w = await world("answer-held-beside");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const before = await w.original.image();
      await editLink(w, edge, { properties: { note: "mine" } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      const between = await w.original.image();
      await editLink(w, edge, { properties: { weight: 2 } });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(between);
      await filled(w);
      expect(await offered(w)).toEqual([["update_edge", { weight: 2 }]]);
      await released(w);
      await w.restore(before);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["update_edge", { note: "mine", weight: 2 }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps a lost edit of a title made after one that still waits, where an older offer was released in between",
    async () => {
      const w = await world("answer-waiting-older");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { body: "mine" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      const again = await w.image();
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { body: "mine" }]]);
      await edit(w, id, { title: "second" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(again);
      const last = await w.image();
      await edit(w, id, { title: "waits" });
      value(await w.device.drain());
      expect((await queue(w.device)).at(-1)?.reason).toBe(
        "ancestor_unavailable",
      );
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      await edit(w, id, { title: "newest" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(last);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title: "first",
        body: "mine",
      });
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "newest" }]]);
    },
    TIMEOUT,
  );

  it(
    "keeps what the person typed over two lost edits of a body the note never had, where both are released at once",
    async () => {
      const w = await world("answer-two-offers");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const again = await w.original.image();
      for (const [body, back] of [
        ["one", image],
        ["two", again],
      ] as const) {
        await edit(w, id, { body });
        // The first goes back whole, and the second laid on the server's item.
        if (body === "two") expect(await answered(w)).toBe("accepted");
        else {
          value(await w.device.drain());
          value(await w.device.catchUp());
        }
        value(await w.device.forget());
        await w.restore(back);
        expect((await w.device.catchUp()).ok).toBe(false);
        await filled(w);
      }
      expect(await offered(w)).toEqual([
        ["update_item", { title: "first", body: "one" }],
        ["update_item", { body: "two" }],
      ]);
      await edit(w, id, { body: "typed over" });
      value(await w.device.drain());
      for (let release = 1; release <= 2; release += 1) {
        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
      }
      expect((await w.client().getItem(id)).data.item.properties.body).toBe(
        "typed over",
      );
    },
    TIMEOUT,
  );

  it(
    "takes a conflicted copy that another client deleted for good before its answer came for no restore",
    async () => {
      const w = await world("answer-copy-late");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.forget());
      await w.restore(image);
      await theirs(w, id, { title: "theirs" });
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      w.loseAnswers((method) => method !== "GET");
      await w.device.drain();
      w.loseAnswers(() => false);
      const copy = writesTo(w, "POST /items").at(-1)?.body.id as string;
      expect((await w.client().getItem(copy)).ok).toBe(true);
      expect((await w.client().deleteItem(copy)).ok).toBe(true);
      expect((await w.client().purgeItem(copy)).ok).toBe(true);
      value(await w.device.catchUp());
      const [late] = value(await w.device.drain()).verdicts;
      expect(late?.conflicted_copy_id).toBe(copy);
      expect((await w.device.catchUp()).ok).toBe(true);
    },
    TIMEOUT,
  );

  it.each(["took it out", "took it out and edited it"])(
    "makes again a note the person binned where another client then %s, and the copy had read only that",
    async (how) => {
      const w = await world("answer-unbinned-since");
      const image = await w.original.image();
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      expect(await answered(w)).toBe("accepted");
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      if (how.includes("edited")) await theirs(w, id, { body: "theirs" });
      value(await w.device.drain());
      const held = value(await w.device.get(id));
      expect(held.state).toBe("active");
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", held.properties]]);
    },
    TIMEOUT,
  );

  it.each([
    ["makes again", "was made", "the answer's read"],
    ["makes again", "was made", "the stream"],
    ["leaves out of the bin", "was binned", "the answer's read"],
    ["leaves out of the bin", "was binned", "the stream"],
  ])(
    "%s a note another client took out of the bin before the device heard its own move there, where the server went back to before it %s and %s showed the note",
    async (_, point, shownBy) => {
      const w = await world("answer-binned-late");
      const before = await w.original.image();
      const { id } = await note(w.client(), "first");
      const image = point === "was made" ? before : await w.original.image();
      const lost = await note(w.client(), "lost");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      w.loseAnswers((method) => method === "DELETE");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      if (shownBy === "the stream") {
        value(await w.device.catchUp());
        expect(await answered(w)).toBe("accepted");
      } else {
        value(await w.device.drain());
        expect(value(await w.device.get(id)).state).toBe("active");
      }
      await w.restore(image);
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => [write.kind, write.item_id]).sort()).toEqual(
        [
          ...(point === "was made" ? [["create_item", id]] : []),
          ["create_item", lost.id],
        ].sort(),
      );
    },
    TIMEOUT,
  );

  it(
    "takes a note another client took out of the bin before the device heard its own move there for no restore",
    async () => {
      const w = await world("answer-binned-no-restore");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      w.loseAnswers((method) => method === "DELETE");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      value(await w.device.catchUp());
      value(await w.device.drain());
      value(await w.device.catchUp());
      expect(value(await w.device.get(id)).state).toBe("active");
    },
    TIMEOUT,
  );

  it.each(["before the server went back", "on the restored server"])(
    "finds a restore that lost a note's move into the bin, where another client tagged the note %s",
    async (when) => {
      const w = await world("answer-binned-tagged");
      const { id } = await note(w.client(), "binned");
      const tagged = (await note(w.client(), "tagged")).id;
      value(await w.device.catchUp());
      const theirTag = async () =>
        expect((await w.client().addTags(id, ["theirs"])).ok).toBe(true);
      if (when === "before the server went back") await theirTag();
      const image = await w.original.image();
      value(await w.device.addTag(tagged, "mine"));
      value(await w.device.deleteItem(id));
      w.answerInstead((method) =>
        method === "GET" && w.sent.includes(`DELETE /items/${id}`)
          ? { status: 503, body: {} }
          : undefined,
      );
      await w.device.drain();
      w.answerInstead(() => undefined);
      await w.restore(image);
      if (when === "on the restored server") await theirTag();
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => [write.kind, write.item_id])).toEqual([
        ["add_tag", tagged],
      ]);
      // `device/restored-trash-kept-out`: their tag reached the copy after the move was sent.
      expect(value(await w.device.get(id)).state).toBe("active");
    },
    TIMEOUT,
  );

  it.each([
    ["edited", "heard at once"],
    ["edited", "heard late"],
    ["tagged", "heard late"],
  ])(
    "leaves out of the bin a note another client took out of it, where the person %s it on the restored server, their own move there %s",
    async (did, when) => {
      const w = await world("answer-unbinned-edited-there");
      const { id } = await note(w.client(), "first");
      const image = await w.original.image();
      const lost = await note(w.client(), "lost");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      w.loseAnswers((method) => method === "DELETE" && when === "heard late");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      value(await w.device.drain());
      if (when === "heard at once") value(await w.device.catchUp());
      await w.restore(image);
      if (did === "edited") await edit(w, id, { body: "typed" });
      else value(await w.device.addTag(id, "mine"));
      value(await w.device.drain());
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => [write.kind, write.item_id])).toEqual([
        ["create_item", lost.id],
      ]);
    },
    TIMEOUT,
  );

  it(
    "stops a folder whose file's delete the restored server lost, where another client had tagged the note",
    async () => {
      const w = await world("answer-binned-file");
      const { id } = await note(w.client(), "binned");
      const made = await w.client().createFolder({
        title: "Notes",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const dir = join(tempFolder("marfa-answer-binned-file-"), "Notes");
      mkdirSync(dir);
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: w.url,
        key: w.original.workingKey,
      });
      value(await folder.add(made.data.item.id));
      value(await folder.push());
      const files = () => readdirSync(dir).filter((one) => one.endsWith(".md"));
      expect(files()).toHaveLength(1);
      expect((await w.client().addTags(id, ["theirs"])).ok).toBe(true);
      const image = await w.original.image();
      rmSync(join(dir, files()[0] ?? ""));
      w.answerInstead((method) =>
        method === "GET" && w.sent.includes(`DELETE /items/${id}`)
          ? { status: 503, body: {} }
          : undefined,
      );
      value(await folder.scan());
      await pastTheGrace();
      value(await folder.push());
      w.answerInstead(() => undefined);
      expect(w.sent).toContain(`DELETE /items/${id}`);
      await w.restore(image);
      await folder.pull();
      const pushed = await folder.push();
      expect(pushed.ok ? "" : pushed.refusal.raw).toContain("server_restored");
      expect(files()).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(["heard at once", "heard late"])(
    "makes again a note another client took out of the bin, where the person edited it once the server went back, their own move there %s",
    async (when) => {
      const w = await world("answer-unbinned-edited");
      const image = await w.original.image();
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      value(await w.device.deleteItem(id));
      w.loseAnswers((method) => method === "DELETE" && when === "heard late");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(image);
      await edit(w, id, { body: "typed" });
      value(await w.device.drain());
      expect(value(await w.device.get(id)).state).toBe("active");
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => [write.kind, write.item_id]).sort()).toEqual(
        [
          ["create_item", id],
          ["update_item", id],
        ],
      );
    },
    TIMEOUT,
  );

  it(
    "leaves out of the bin through a second restore a note another client took out of it",
    async () => {
      const w = await world("answer-unbinned-twice");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const again = await w.original.image();
      value(await w.device.deleteItem(id));
      value(await w.device.drain());
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      value(await w.device.catchUp());
      for (const back of [image, again]) {
        // The witness: a note made since the image is offered, so the comparison ran.
        const lost = await note(w.client(), "lost");
        value(await w.device.catchUp());
        await w.restore(back);
        await filled(w);
        const offers = (await queue(w.device)).filter(
          (write) => write.reason === "server_restored",
        );
        expect(offers.map((write) => write.item_id)).toContain(lost.id);
        expect(offers.map((write) => write.item_id)).not.toContain(id);
      }
    },
    TIMEOUT,
  );

  it(
    "leaves out of the bin a note another client took out of a folder's trash before the device heard its own delete of the folder",
    async () => {
      const w = await world("answer-binned-folder");
      const folder = (await note(w.client(), "folder")).id;
      const { id } = await note(w.client(), "taken along");
      const { id: other } = await note(w.client(), "taken along too");
      for (const child of [id, other])
        await parentOf(w.client(), folder, child);
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.deleteItem(folder));
      w.loseAnswers((method) => method === "DELETE");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.client().restoreItem(id)).ok).toBe(true);
      value(await w.device.catchUp());
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await filled(w);
      const offers = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(offers.map((write) => [write.kind, write.item_id]).sort()).toEqual(
        [
          ["trash_named_item", folder],
          ["trash_named_item", other],
        ].sort(),
      );
    },
    TIMEOUT,
  );

  it(
    "sends the next save of an open editor on the one the restored server took, where the server had lost an edit of the item",
    async () => {
      const w = await world("answer-typed-behind");
      const { id, version } = await note(w.client(), "first");
      const save = async (body: string) =>
        value(
          await w.device.update(id, {
            version,
            properties: { body },
            asRead: true,
          }),
        );
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.forget());
      await w.restore(image);
      await save("one");
      await save("two");
      await answered(w);
      expect((await queue(w.device)).map((write) => write.verdict)).toEqual([
        "accepted",
        null,
      ]);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "mine" }]]);
      const [typed] = value(await w.device.drain()).verdicts;
      expect([typed?.verdict, typed?.conflicted_copy_id]).toEqual([
        "accepted",
        null,
      ]);
      expect((await w.client().getItem(id)).data.item.properties.body).toBe(
        "two",
      );
    },
    TIMEOUT,
  );

  it.each(["nobody", "another client"])(
    "sends what the person types over an edit offered back, where %s had changed the item since",
    async (who) => {
      const w = await world("answer-typed-over");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      if (who !== "nobody") await theirs(w, id, { body: "theirs" });
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "mine" }]]);
      await edit(w, id, { title: "typed over" });
      const [typed] = value(await w.device.drain()).verdicts;
      expect([typed?.verdict, typed?.reason]).toEqual(["accepted", null]);
      expect((await w.client().getItem(id)).data.item.properties.title).toBe(
        "typed over",
      );
    },
    TIMEOUT,
  );

  it.each(["an item", "a link"])(
    "offers nothing of a lost edit of %s that the person typed over before the copy found the restore, and sends what they typed",
    async (what) => {
      const w = await world("answer-typed-early");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const type = (text: string) =>
        what === "an item"
          ? edit(w, a, { title: text })
          : editLink(w, edge, { properties: { note: text } });
      const image = await w.original.image();
      await type("mine");
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await type("early");
      await filled(w);
      expect(await offered(w)).toEqual([]);
      await type("latest");
      for (let sent = 1; sent <= 2; sent += 1) value(await w.device.drain());
      const waiting = (await queue(w.device)).filter(
        (write) => write.verdict !== "accepted",
      );
      expect(waiting).toEqual([]);
      expect(
        what === "an item"
          ? (await w.client().getItem(a)).data.item.properties
          : (await link(w, edge)).properties,
      ).toMatchObject(
        what === "an item" ? { title: "latest" } : { note: "latest" },
      );
    },
    TIMEOUT,
  );

  it.each(["before the copy filled", "while the edit waited"])(
    "keeps both titles where another client set it too %s",
    async (when) => {
      const w = await world("answer-both-set");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      expect(await answered(w)).toBe("accepted");
      value(await w.device.forget());
      await w.restore(image);
      if (when === "before the copy filled")
        await theirs(w, id, { title: "theirs" });
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "mine" }]]);
      if (when !== "before the copy filled")
        await theirs(w, id, { title: "theirs" });
      await released(w);
      // The refused edit goes again, as a copy, on the next drain.
      await released(w);
      const copy = (await queue(w.device)).at(-1)?.conflicted_copy_id ?? "";
      expect((await w.client().getItem(id)).data.item.properties.title).toBe(
        "theirs",
      );
      expect((await w.client().getItem(copy)).data.item.properties.title).toBe(
        "mine",
      );
    },
    TIMEOUT,
  );

  it(
    "puts back only what a whole edit changed, beside another client's newer body",
    async () => {
      const w = await world("answer-whole");
      const { id } = await note(w.client(), "first");
      await theirs(w, id, { body: "old" });
      value(await w.device.catchUp());
      const image = await w.original.image();
      const { version } = value(await w.device.get(id));
      const properties = { title: "mine", body: "old" };
      value(await w.device.update(id, { version, properties, replace: true }));
      expect(await answered(w)).toBe("accepted");
      value(await w.device.forget());
      await w.restore(image);
      await theirs(w, id, { body: "theirs" });
      await filled(w);
      await released(w);
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title: "mine",
        body: "theirs",
      });
    },
    TIMEOUT,
  );

  it(
    "keeps what a create changed in the item its key already named, but not what the person wrote over since",
    async () => {
      const w = await world("answer-keyed");
      await keyed(w, { title: "first" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      const id = value(await w.device.list())[0]?.id ?? "";
      const image = await w.original.image();
      await keyed(w, { title: "second", body: "mine" });
      expect(await answered(w)).toBe("accepted");
      value(await w.device.forget());
      await w.restore(image);
      await edit(w, id, { title: "third" });
      value(await w.device.drain());
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { body: "mine" }]]);
      await released(w);
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title: "third",
        body: "mine",
      });
    },
    TIMEOUT,
  );

  it.each([
    ["this device", "never read the item back"],
    ["this device", "read the item back since"],
    ["another client", "read the item back since"],
    ["another client, whose edit of it is lost too,", "never read it back"],
  ])(
    "offers once, as an edit, what a create changed in the item %s had made under its key, and keeps another client's newer title, where the copy %s",
    async (who, how) => {
      const w = await world("answer-keyed-once");
      if (who === "this device") await keyed(w, { title: "first" });
      else {
        const { source } = (await w.client().getCurrentKey()).data;
        const made = await w.client().createItem({
          type: "core.note",
          tier: "library",
          properties: { title: "first" },
          source,
          source_id: "one",
        });
        expect(made.ok, JSON.stringify(made.error)).toBe(true);
      }
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.forget());
      const id = value(await w.device.list())[0]?.id ?? "";
      const image = await w.original.image();
      if (who.includes("lost")) await theirs(w, id, { title: "lost" });
      await keyed(w, { title: "second" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await theirs(w, id, { title: "theirs" });
      if (how.startsWith("read")) value(await w.device.drain());
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "second" }]]);
      // The first release finds the newer title, and the next sends a conflicted copy.
      for (let release = 1; release <= 2; release += 1) {
        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
      }
      await filled(w);
      const held = value(await w.device.list()).map((item) => [
        item.id === id,
        item.properties.title,
      ]);
      expect(held.sort()).toEqual([
        [false, "second"],
        [true, "theirs"],
      ]);
    },
    TIMEOUT,
  );

  it(
    "offers what a create changed in the item its key already named no second time after another restore",
    async () => {
      const w = await world("answer-keyed-again");
      await keyed(w, { title: "first" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.forget());
      const image = await w.original.image();
      await keyed(w, { title: "second" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      const first = await offered(w);
      expect(first).toEqual([["update_item", { title: "second" }]]);
      const again = await w.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(again);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([
        ...first,
        ["create_item", { title: "lost" }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "offers a create with tags once, where the item its key already named never took it",
    async () => {
      const w = await world("answer-keyed-tags");
      await keyed(w, { title: "first" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.forget());
      const image = await w.original.image();
      await keyed(w, { title: "second" }, ["red"]);
      await answered(w);
      expect((await queue(w.device))[0]?.verdict).toBe("accepted");
      await w.restore(image);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "second" }]]);
      // The tag was never sent, so it still waits as the person's own.
      const tags = (await queue(w.device)).filter(
        (write) => write.kind === "add_tag",
      );
      expect(tags.map((write) => write.verdict)).toEqual([null]);
    },
    TIMEOUT,
  );

  it.each([
    "never read it back",
    "learned of it from the stream",
    "read it back",
  ])(
    "offers a lost create once, as an edit of the item its key already named, and then a later edit of the item that another restore loses, where the copy %s",
    async (how) => {
      const w = await world("create-once");
      const { source } = (await w.client().getCurrentKey()).data;
      const made = await w.client().createItem({
        type: "core.note",
        tier: "library",
        properties: { title: "first" },
        source,
        source_id: "one",
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const { id } = made.data.item;
      value(await w.device.catchUp());
      const image = await w.original.image();
      await keyed(w, { title: "mine" });
      if (how === "read it back") value(await w.device.drain());
      else expect(await answered(w)).toBe("accepted");
      if (how !== "never read it back") value(await w.device.catchUp());
      await w.restore(image);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { title: "mine" }]]);
      value(await w.device.drain());

      const again = await w.image();
      await edit(w, id, { body: "since" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(again);
      await filled(w);
      expect(await offered(w)).toEqual([
        ["update_item", { title: "mine" }],
        ["update_item", expect.objectContaining({ body: "since" })],
      ]);
      await released(w);
      const kept = JSON.stringify(value(await w.device.list()));
      for (const word of ["mine", "since"]) expect(kept).toContain(word);
    },
    TIMEOUT,
  );

  it.each([
    ["under a source key", "an edit"],
    ["under a source key", "a tag"],
    ["with no source key", "an edit"],
    ["with no source key", "a tag"],
  ])(
    "makes again a note made %s and sends %s behind it, where the copy had not read the note back",
    async (key, behind) => {
      const w = await world("create-ahead");
      const image = await w.original.image();
      if (key === "under a source key") await keyed(w, { title: "mine" });
      else
        value(
          await w.device.create({
            type: "core.note",
            tier: "library",
            properties: { title: "mine" },
          }),
        );
      expect(await answered(w)).toBe("accepted");
      const id = value(await w.device.list())[0]?.id ?? "";
      if (behind === "a tag") value(await w.device.addTag(id, "later"));
      else await edit(w, id, { body: "later" });
      await w.restore(image);
      await filled(w);
      value(await w.device.drain());
      const properties =
        behind === "a tag"
          ? { title: "mine" }
          : { title: "mine", body: "later" };
      const notes = async () =>
        value(await w.device.list()).map((item) => item.properties);
      expect(await notes()).toEqual([properties]);
      // What stands ahead of the create in the queue goes one drain after it.
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      await released(w);
      expect(await notes()).toEqual([properties]);
      const [held] = value(await w.device.list());
      const read = await w.client().getItem(held?.id ?? "");
      expect(read.data.item.properties).toEqual(properties);
      expect(read.data.metadata.tags).toEqual(
        behind === "a tag" ? ["later"] : [],
      );
    },
    TIMEOUT,
  );

  it.for([
    "as the server is put back",
    "as the stream shows the create, and the log then ages past the copy's cursor",
  ])(
    "sends an edit queued behind a lost create on the item its key already named, and offers the create beside it, where the edit waits %s",
    { timeout: TIMEOUT },
    async (when, { signal }) => {
      const w = await world("create-behind");
      await keyed(w, { title: "first", body: "first" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      const known = value(await w.device.list())[0]?.id;
      const image = await w.original.image();
      await keyed(w, { title: "mine" });
      const own = value(await w.device.list()).find(
        (item) => item.id !== known,
      );
      await edit(w, own?.id ?? "", { body: "later" });
      await answered(w);
      if (when.includes("ages")) {
        const { cursor } = value(await w.device.catchUp());
        await w.restore(image);
        await ageLogPast(w, image, cursor, signal);
      } else await w.restore(image);
      await filled(w);
      value(await w.device.drain());
      const read = async () =>
        (await w.client().getItem(known ?? "")).data.item.properties;
      expect(await read()).toEqual({ title: "first", body: "later" });
      // Behind an aged log the whole item is put back, beside what the edit made of it.
      const whole = when.includes("ages");
      expect(await offered(w)).toEqual([
        ["update_item", { title: "mine", ...(whole && { body: "later" }) }],
      ]);
      await released(w);
      expect(await read()).toEqual({
        title: whole ? "first" : "mine",
        body: "later",
      });
      const same = value(await w.device.list({ limit: 50 })).filter(
        (item) => item.properties.title === "mine",
      );
      expect(same.map((item) => item.id === known)).toEqual([!whole]);
    },
  );

  it.for([
    ["note the person pinned", "as the server is put back"],
    ["task outside the slice", "as the server is put back"],
    ["task outside the slice", "once the stream had shown it"],
    ["task outside the slice", "before any event of it"],
  ])(
    "offers at the first fill a %s, made under a source key and not read back, that a restore loses %s",
    { timeout: TIMEOUT },
    async ([what, when], { signal }) => {
      const w = await world("create-unread");
      await note(w.client(), "before");
      let { cursor } = value(await w.device.catchUp());
      const image = await w.original.image();
      const type = what.startsWith("task") ? "core.task" : "core.note";
      await keyed(w, { title: "mine" }, [], type);
      if (type === "core.note") {
        const own = value(await w.device.list()).find(
          (item) => item.properties.title === "mine",
        );
        value(await w.device.pin(own?.id ?? ""));
      }
      expect(await answered(w)).toBe("accepted");
      if (when === "once the stream had shown it")
        ({ cursor } = value(await w.device.catchUp()));
      await w.restore(image);
      if (when !== "as the server is put back")
        await ageLogPast(w, image, cursor, signal);
      expect((await w.device.catchUp()).ok).toBe(false);
      value(await w.device.hydrate(["core.note"], "library"));
      expect(await offered(w)).toEqual([["create_item", { title: "mine" }]]);
      await released(w);
      const there = await w.client().listItems({ type, limit: 50 });
      expect(there.data.data.map((item) => item.properties.title)).toContain(
        "mine",
      );
    },
  );

  it(
    "offers a task outside the slice that a restore loses, made under a source key, shown by the stream and not read back, where the connection drops before the comparison ends",
    async () => {
      const w = await world("create-unread-cut");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const { edge_id: link } = value(
        await w.device.createEdge({
          source: from.id,
          target: to.id,
          type: "references",
        }),
      );
      value(await w.device.drain());
      value(await w.device.catchUp());
      value(await w.device.deleteEdge(link ?? ""));
      value(await w.device.drain());
      await keyed(w, { title: "mine" }, [], "core.task");
      expect(await answered(w)).toBe("accepted");
      value(await w.device.catchUp());
      await w.restore(image);
      expect((await w.device.catchUp()).ok).toBe(false);
      // The removed link is read after each answer is judged.
      let cut = 0;
      w.answerInstead((method, path) => {
        if (method !== "GET" || path !== `/edges/${String(link)}`)
          return undefined;
        cut += 1;
        return { status: 503, body: {} };
      });
      expect((await w.device.hydrate(["core.note"], "library")).ok).toBe(false);
      expect(cut).toBeGreaterThan(0);
      w.answerInstead(() => undefined);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", { title: "mine" }]]);
    },
    TIMEOUT,
  );

  it.each(["before", "after"])(
    "offers nothing of a create not read back whose item another client deleted for good %s the device's last event, with no restore",
    async (when) => {
      const w = await world("create-purged");
      await keyed(w, { title: "mine" }, [], "core.task");
      expect(await answered(w)).toBe("accepted");
      value(await w.device.catchUp());
      const [there] = (await w.client().listItems({ type: "core.task" })).data
        .data;
      const id = there?.id ?? "";
      expect((await w.client().deleteItem(id)).ok).toBe(true);
      const purged = await w.client().purgeItem(id);
      expect(purged.ok, JSON.stringify(purged.error)).toBe(true);
      if (when === "before") value(await w.device.catchUp());
      value(await w.device.hydrate(["core.note", "core.bookmark"], "library"));
      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "leaves an item another client made at the ID of a lost note, and what the person writes to it, where the note went back as a conflicted copy",
    async () => {
      const w = await world("create-as-copy");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "mine");
      await sent(w.device);
      await w.restore(image);
      await filled(w);
      const theirs = await w.client().createItem({
        id,
        type: "core.note",
        tier: "library",
        properties: { title: "theirs" },
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      // The first release finds the ID taken, and the next sends a conflicted copy.
      for (let release = 1; release <= 2; release += 1) {
        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
      }
      value(await w.device.catchUp());
      await edit(w, id, { body: "later" });
      value(await w.device.hydrate(["core.note", "core.task"], "library"));
      value(await w.device.drain());
      const held = value(await w.device.list()).map((item) => [
        item.id === id,
        item.properties,
      ]);
      expect(held).toHaveLength(2);
      expect(held).toContainEqual([false, { title: "mine" }]);
      expect(held).toContainEqual([true, { title: "theirs", body: "later" }]);
    },
    TIMEOUT,
  );

  it.each(["still waits", "was withdrawn"])(
    "offers a lost edit no second time after another restore, where the first offer %s",
    async (how) => {
      const w = await world("answer-once");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      value(await w.device.drain());
      value(await w.device.forget());
      await w.restore(image);
      await theirs(w, id, { body: "theirs" });
      await filled(w);
      const first = await offered(w);
      expect(first).toEqual([["update_item", { title: "mine" }]]);
      if (how === "was withdrawn")
        for (const write of await queue(w.device))
          value(await w.device.withdraw(write.id));
      const again = await w.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(again);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([
        ...(how === "still waits" ? first : []),
        ["create_item", { title: "lost" }],
      ]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a link's edit the server still holds that another client changed since, where a fill that couldn't read the log whole was cut short",
    async () => {
      const w = await world("answer-fill-cut");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      await editLink(w, edge, { properties: { weight: 2 } });
      expect(await answered(w)).toBe("accepted");
      await theirLink(w, edge, { weight: 3 });
      w.spoilEvents("edge.updated");
      w.answerInstead((_, path) =>
        path === "/items" ? { status: 503, body: {} } : undefined,
      );
      expect(
        (await w.device.hydrate(["core.note", "core.task"], "library")).ok,
      ).toBe(false);
      w.answerInstead(() => undefined);
      w.spoilEvents(undefined);
      await filled(w);
      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "takes away again what a whole edit had left out",
    async () => {
      const w = await world("answer-whole-drop");
      const { id } = await note(w.client(), "first");
      await theirs(w, id, { body: "old" });
      value(await w.device.catchUp());
      const image = await w.original.image();
      const { version } = value(await w.device.get(id));
      value(
        await w.device.update(id, {
          version,
          properties: { title: "mine" },
          replace: true,
        }),
      );
      expect(await answered(w)).toBe("accepted");
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title: "mine",
      });
      value(await w.device.forget());
      await w.restore(image);
      await filled(w);
      await released(w);
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title: "mine",
      });
    },
    TIMEOUT,
  );

  it.each([
    ["a tag", ""],
    ["a pin", ""],
    ["a read it still owed", ""],
    ["a tag", ", and another client edited it again while the copy filled"],
  ])(
    "keeps an edit the stream had shown, where %s had the device read the item before it found the restore%s",
    async (what, during) => {
      const w = await world("answer-read-past");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { body: "mine" });
      value(await w.device.drain());
      if (what === "a read it still owed") {
        value(await w.device.addTag(id, "red"));
        expect(await answered(w)).toBe("accepted");
      }
      value(await w.device.catchUp());
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await theirs(w, id, { title: "two" });
      if (what === "a tag") value(await w.device.addTag(id, "red"));
      if (what === "a pin") value(await w.device.pin(id));
      value(await w.device.drain());
      expect(value(await w.device.get(id)).properties).toEqual({
        title: "two",
      });
      expect((await w.device.catchUp()).ok).toBe(false);
      let title = "two";
      w.sent.splice(0);
      w.answerInstead(async (_, path) => {
        const replays = path === "/events" && w.sent.includes("GET /items");
        if (during !== "" && replays && title === "two") {
          title = "three";
          await theirs(w, id, { title });
        }
        return undefined;
      });
      await filled(w);
      w.answerInstead(() => undefined);
      expect(title).toBe(during === "" ? "two" : "three");
      expect(await offered(w)).toEqual([["update_item", { body: "mine" }]]);
      await released(w);
      expect((await w.client().getItem(id)).data.item.properties).toEqual({
        title,
        body: "mine",
      });
    },
    TIMEOUT,
  );

  it(
    "keeps an edit the stream had shown, where the restored server answered the read still owed after it and its log aged past the copy's cursor",
    async ({ signal }) => {
      const w = await world("answer-read-aged");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { body: "mine" });
      expect(await answered(w)).toBe("accepted");
      const { cursor } = value(await w.device.catchUp());
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await theirs(w, id, { title: "two" });
      value(await w.device.drain());
      expect(value(await w.device.get(id)).properties).toEqual({
        title: "two",
      });
      await ageLogPast(w, image, cursor, signal);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { body: "mine" }]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit the stream had shown, where a read let the item go from the slice before the device found the restore",
    async () => {
      const w = await world("answer-read-outside");
      const made = await w.client().createItem({
        type: "core.note",
        tier: "feed",
        properties: { title: "first" },
      });
      const { id, version } = made.data.item;
      const image = await w.original.image();
      const moved = await w
        .client()
        .updateItem(id, { version, tier: "library" } as never);
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      value(await w.device.catchUp());
      await edit(w, id, { body: "mine" });
      value(await w.device.drain());
      value(await w.device.catchUp());
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await theirs(w, id, { title: "two" });
      value(await w.device.addTag(id, "red"));
      value(await w.device.drain());
      expect((await w.device.get(id)).ok).toBe(false);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["update_item", { body: "mine" }]]);
    },
    TIMEOUT,
  );

  it(
    "lays nothing of a link's edit the stream had shown over another client's later one, where the device read the link and let it go before it found the restore",
    async () => {
      const w = await world("answer-link-let-go");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      await editLink(w, edge, { properties: { weight: 2 } });
      value(await w.device.drain());
      const image = await w.original.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(image);
      await theirLink(w, edge, { weight: 3 });
      const { version } = (await w.client().getItem(a)).data.item;
      const moved = await w
        .client()
        .updateItem(a, { version, tier: "feed" } as never);
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      value(await w.device.pin(a));
      expect(value(await w.device.edge(edge)).version).toBe(3);
      value(await w.device.unpin(a));
      expect((await w.device.edge(edge)).ok).toBe(false);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", { title: "lost" }]]);
    },
    TIMEOUT,
  );

  it(
    "brings back no conflicted copy another client deleted for good, where the device read the item before it found the restore",
    async () => {
      const w = await world("answer-copy-purged");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await theirs(w, id, { body: "theirs" });
      await edit(w, id, { body: "mine" });
      w.loseAnswers((method) => method === "PATCH");
      await w.device.drain();
      w.loseAnswers(() => false);
      const copies = await w
        .client()
        .rawRequest("/items?limit=1&tags=conflicted-copy");
      const [copy] = (copies.data as { data: { id: string }[] }).data;
      if (!copy) throw new Error("the edit made no conflicted copy");
      expect((await w.client().deleteItem(copy.id)).ok).toBe(true);
      expect((await w.client().purgeItem(copy.id)).ok).toBe(true);
      value(await w.device.catchUp());
      value(await w.device.drain());
      expect((await queue(w.device))[0]?.conflicted_copy_id).toBe(copy.id);
      await theirs(w, id, { title: "later" });
      value(await w.device.catchUp());
      await w.restore(image);
      for (const title of ["one", "two", "three"])
        await theirs(w, id, { title });
      value(await w.device.pin(id));
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each(["now", "in its history"])(
    "keeps nothing of an edit the stream had shown that the restored server still holds %s, where the device read the item before it found the restore",
    async (where) => {
      const w = await world("answer-read-held");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      await edit(w, id, { body: "mine" });
      value(await w.device.drain());
      const image = await w.original.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(image);
      if (where === "in its history") await theirs(w, id, { title: "theirs" });
      value(await w.device.transitionItem(id, "archived"));
      value(await w.device.drain());
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["create_item", { title: "lost" }]]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit of an item the server lost where the person edited the item again before the copy found the restore",
    async () => {
      const w = await world("answer-next-item");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await edit(w, id, { title: "mine" });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await edit(w, id, { body: "next" });
      value(await w.device.drain());
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      const waiting = (await queue(w.device)).filter(
        (write) => write.verdict === "blocked",
      );
      expect(
        waiting.map(({ body }) => (body as { properties: unknown }).properties),
      ).toEqual([{ body: "next" }, { title: "mine" }]);
    },
    TIMEOUT,
  );

  it(
    "keeps an edit of a link the server lost where the next one was made from another client's",
    async () => {
      const w = await world("answer-next-link");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await editLink(w, edge, { properties: { weight: 2 } });
      expect(await answered(w)).toBe("accepted");
      await w.restore(image);
      await theirLink(w, edge, { note: "theirs" });
      await note(w.client(), "at the head");
      // The copy takes the change of the link, and not the check at the log's head.
      w.cutStreams(1);
      expect((await w.device.catchUp()).ok).toBe(false);
      await editLink(w, edge, { properties: { note: "next" } });
      value(await w.device.drain());
      expect((await queue(w.device)).at(-1)?.verdict).toBe("accepted");
      w.cutStreams(undefined);
      expect((await w.device.catchUp()).ok).toBe(false);
      await filled(w);
      expect(await offered(w)).toEqual([["update_edge", { weight: 2 }]]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a link's edit the restored server took, where another client changed the link between the fill and the answer",
    async () => {
      const w = await world("answer-late");
      const a = (await note(w.client(), "a")).id;
      const b = (await note(w.client(), "b")).id;
      const edge = await linked(w, a, b, "references");
      value(await w.device.catchUp());
      const image = await w.original.image();
      await note(w.client(), "lost");
      value(await w.device.catchUp());
      await w.restore(image);
      await editLink(w, edge, { properties: { weight: 2 } });
      w.loseAnswers((method) => method === "PATCH");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect((await w.device.catchUp()).ok).toBe(false);
      value(await w.device.hydrate(["core.note"], "library"));
      expect((await link(w, edge)).properties).toEqual({ weight: 2 });
      await theirLink(w, edge, { weight: 3 });
      value(await w.device.drain());
      value(await w.device.catchUp());
      expect(await offered(w)).toEqual([["create_item", { title: "lost" }]]);
    },
    TIMEOUT,
  );
});
