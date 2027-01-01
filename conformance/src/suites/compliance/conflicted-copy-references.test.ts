import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackFolder,
  trackItem,
  trackKey,
  trackView,
} from "../../utils/setup.js";
import { openEventStream } from "../../utils/sse.js";
import { awaitStreamCursor, collectUntil } from "../../utils/stream.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "conflicted-copy-references",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;
const named = (label: string) => `${label} ${ctx.runId} ${(counter += 1)}`;

async function note(title: string, body = "a target"): Promise<string> {
  const r = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title, body },
  });
  expect(r.ok, JSON.stringify(r.error)).toBe(true);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

/** A name no other item or placed file answers to, with no space. */
const slug = (label: string) => `${label}-${ctx.runId}-${(counter += 1)}`;

async function folder(): Promise<string> {
  const made = await client.createFolder({ title: named("folder") });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackFolder(ctx, made.data.item.id);
  return made.data.item.id;
}

async function place(item: string, into: string, path: string) {
  const made = await client.createEdge({
    from_id: item,
    to_id: into,
    edge_type: "in-folder",
    properties: { path },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackEdge(ctx, made.data.edge.id);
  return made.data.edge;
}

async function file(title?: string): Promise<string> {
  const upload = await client.uploadBlob(
    new TextEncoder().encode(slug("bytes")),
    "image/png",
  );
  expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
  const made = await client.createItem({
    type: "core.file",
    source: ctx.source,
    properties: {
      blob_ref: upload.data.hash,
      mime_type: "image/png",
      ...(title === undefined ? {} : { title }),
    },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

async function link(from: string, type: string, to: string): Promise<void> {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: type,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackEdge(ctx, made.data.edge.id);
}

async function conflict(
  body: string | ((original: string) => string),
  options: {
    title?: string;
    writer?: MarfaClient;
    base?: string;
    before?: (original: string) => Promise<void>;
  } = {},
): Promise<{ original: string; copy: string }> {
  const title = options.title ?? named("original");
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title, body: options.base ?? "before" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const original = made.data.item.id;
  trackItem(ctx, original);
  await options.before?.(original);
  const { version } = made.data.item;
  const winner = await client.updateItem(original, {
    properties: { body: "the winner's body" },
    version,
  });
  expect(winner.ok, JSON.stringify(winner.error)).toBe(true);
  const resolved = await (options.writer ?? client).rawRequest<{
    conflict_resolution?: { conflicted_copy_id?: string };
  }>(`/items/${original}?conflict=auto`, {
    method: "PATCH",
    body: {
      properties: { body: typeof body === "string" ? body : body(original) },
      version,
    },
  });
  expect(resolved.ok, JSON.stringify(resolved.error)).toBe(true);
  const copy = resolved.data.conflict_resolution?.conflicted_copy_id ?? "";
  expect(copy).not.toBe("");
  trackItem(ctx, copy);
  return { original, copy };
}

async function referenced(copy: string): Promise<string[]> {
  const edges = await client.listItemEdges(copy, { edge_type: "references" });
  expect(edges.ok, JSON.stringify(edges.error)).toBe(true);
  return edges.data.data.map((edge) => edge.to_id).sort();
}

async function titleOf(id: string): Promise<string> {
  return (await client.getItem(id)).data.item.properties.title as string;
}

async function staleCopy(input: {
  base: string;
  winner: string;
  loser: string;
  edges: { type: string; to: string }[];
}): Promise<{ original: string; copy: string }> {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title: named("edited"), body: input.base },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const original = made.data.item.id;
  trackItem(ctx, original);
  for (const edge of input.edges) {
    const linked = await client.createEdge({
      from_id: original,
      to_id: edge.to,
      edge_type: edge.type,
    });
    expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
    trackEdge(ctx, linked.data.edge.id);
  }
  const { version } = made.data.item;
  const winner = await client.updateItem(original, {
    properties: { body: input.winner },
    version,
  });
  expect(winner.ok, JSON.stringify(winner.error)).toBe(true);
  const resolved = await client.rawRequest<{
    conflict_resolution?: { conflicted_copy_id?: string };
  }>(`/items/${original}?conflict=auto`, {
    method: "PATCH",
    body: { properties: { body: input.loser }, version },
  });
  expect(resolved.ok, JSON.stringify(resolved.error)).toBe(true);
  const copy = resolved.data.conflict_resolution?.conflicted_copy_id ?? "";
  expect(copy).not.toBe("");
  trackItem(ctx, copy);
  return { original, copy };
}

async function typed(id: string, edgeType: string): Promise<string[]> {
  const edges = await client.listItemEdges(id, { edge_type: edgeType });
  expect(edges.ok, JSON.stringify(edges.error)).toBe(true);
  for (const edge of edges.data.data) trackEdge(ctx, edge.id);
  return edges.data.data.map((edge) => edge.to_id).sort();
}

describe("a conflicted copy's references", () => {
  it("links a conflicted copy to each item its body names, once each, by title, id, alias or heading", async () => {
    const [byTitle, byId, byAlias, byHeading, repeated] = await Promise.all([
      note(named("by title")),
      note(named("by id")),
      note(named("by alias")),
      note(named("by heading")),
      note(named("repeated")),
    ]);
    const title = async (id: string) =>
      (await client.getItem(id)).data.item.properties.title as string;
    const body = [
      `[[${await title(byTitle)}]]`,
      `[[${byId}]]`,
      `[[${await title(byAlias)}|shown]]`,
      `[[${await title(byHeading)}#a part]]`,
      `[[${await title(repeated)}]] and again [[${await title(repeated)}]]`,
      `and once more by its id: [[${repeated}]]`,
    ].join("\n");

    const { copy } = await conflict(body);

    expect(await referenced(copy)).toEqual(
      [byTitle, byId, byAlias, byHeading, repeated].sort(),
    );
    const edges = await client.listItemEdges(copy, {
      edge_type: "references",
    });
    expect(edges.data.data.every((edge) => edge.version === 1)).toBe(true);
    for (const edge of edges.data.data) trackEdge(ctx, edge.id);
    const derived = await client.listItemEdges(copy, {
      edge_type: "derived-from",
    });
    expect(derived.data.data).toHaveLength(1);
    trackEdge(ctx, derived.data.data[0]!.id);
  });

  it("does not link a conflicted copy to a link in code or a comment, a heading alone, or a title no item holds", async () => {
    const solo = await note(named("solo"));
    const soloTitle = (await client.getItem(solo)).data.item.properties
      .title as string;
    const late = named("late");

    // The witness: each name below links when it is written where it counts
    // and names one item.
    const control = await conflict(`[[${soloTitle}]] and [[${late}]]`);
    expect(await referenced(control.copy)).toEqual([solo]);

    const skipped = await conflict(
      [
        `\`[[${soloTitle}]]\``,
        "```",
        `[[${soloTitle}]]`,
        "```",
        `<!-- [[${soloTitle}]] -->`,
        `%% [[${soloTitle}]] %%`,
        "[[#a heading of its own]]",
        `[[${late}]]`,
        "[[]]",
      ].join("\n"),
    );
    expect(await referenced(skipped.copy)).toEqual([]);

    const arrived = await note(late);
    const afterwards = await conflict(`[[${late}]]`);
    expect(await referenced(afterwards.copy)).toEqual([arrived]);
  });

  it("does not link a conflicted copy to a title more than one item holds, whole or before its heading", async () => {
    const pair = named("pair");
    const first = await note(pair);
    const whole = named("whole");
    const part = await note(whole);

    const witness = await conflict(`[[${pair}]] and [[${whole}#part]]`);
    expect(await referenced(witness.copy)).toEqual([first, part].sort());

    await note(pair);
    await note(`${whole}#part`);
    const ambiguous = await conflict(`[[${pair}]] and [[${whole}#part]]`);
    expect(await referenced(ambiguous.copy)).toEqual([]);
  });

  it("does not link a conflicted copy to its original, by id or by the title they share", async () => {
    const other = await note(named("other"));
    const otherTitle = (await client.getItem(other)).data.item.properties
      .title as string;
    const title = named("shared title");

    // The witness: each half links an item that is not the original.
    const byId = await conflict((original) => `[[${original}]] [[${other}]]`, {
      title: named("by id"),
    });
    expect(await referenced(byId.copy)).toEqual([other]);
    const byTitle = await conflict(`[[${title}]] [[${otherTitle}]]`, {
      title,
    });
    expect(await referenced(byTitle.copy)).toEqual([other]);
  });

  it("does not link a conflicted copy by a title it holds that has a heading or an alias mark", async () => {
    const base = await note(named("base"));
    const baseTitle = (await client.getItem(base)).data.item.properties
      .title as string;
    for (const mark of ["# notes", "|notes"]) {
      const held = `${baseTitle}${mark}`;
      // The witness: the same name with the mark, where no item holds it,
      // names the item before the mark.
      const open = await conflict(`[[${baseTitle}${mark} more]]`);
      expect(await referenced(open.copy)).toEqual([base]);

      const own = await conflict(`[[${held}]]`, { title: held });
      expect(await referenced(own.copy)).toEqual([]);
    }
  });

  it("links a conflicted copy by id to an item of a hidden type, which no title names", async () => {
    const view = await client.createView({ title: named("a view") });
    expect(view.ok, JSON.stringify(view.error)).toBe(true);
    trackView(ctx, view.data.item.id);
    const viewTitle = view.data.item.properties.title as string;

    const byTitle = await conflict(`[[${viewTitle}]]`);
    expect(await referenced(byTitle.copy)).toEqual([]);
    const byId = await conflict(`[[${view.data.item.id}]]`);
    expect(await referenced(byId.copy)).toEqual([view.data.item.id]);
  });

  it("does not link a conflicted copy to an item in the bin, or to one its writer may not read", async () => {
    const live = await note(named("live"));
    const binned = await note(named("binned"));
    const liveTitle = (await client.getItem(live)).data.item.properties
      .title as string;
    const binnedTitle = (await client.getItem(binned)).data.item.properties
      .title as string;
    const body = `[[${liveTitle}]] [[${live}]] [[${binnedTitle}]] [[${binned}]]`;
    const before = await conflict(body);
    expect(await referenced(before.copy)).toEqual([live, binned].sort());

    expect((await client.deleteItem(binned)).ok).toBe(true);
    const after = await conflict(body);
    expect(await referenced(after.copy)).toEqual([live]);

    const key = async (label: string, edges: Record<string, "write">) => {
      const made = await client.createKey({
        label,
        source: `${ctx.source}-${label}`,
        permissions: [],
        type_permissions: { "core.note": "write", "core.bookmark": "read" },
        edge_permissions: edges,
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      trackKey(ctx, made.data.id);
      return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
    };
    const may = await key("may-reference", { references: "write" });
    const may_not = await key("may-not-reference", { about: "write" });
    const bookmark = await client.createItem({
      type: "core.bookmark",
      source: ctx.source,
      properties: { title: named("readable"), url: "https://example.com/" },
    });
    expect(bookmark.ok, JSON.stringify(bookmark.error)).toBe(true);
    trackItem(ctx, bookmark.data.item.id);
    const task = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: named("unreadable") },
    });
    expect(task.ok, JSON.stringify(task.error)).toBe(true);
    trackItem(ctx, task.data.item.id);
    const reach = [
      bookmark.data.item.properties.title as string,
      task.data.item.properties.title as string,
    ]
      .map((title) => `[[${title}]]`)
      .concat(
        [bookmark.data.item.id, task.data.item.id].map((id) => `[[${id}]]`),
      )
      .join(" ");

    // The witness: a writer holding the edge grant and read on the target.
    const granted = await conflict(reach, { writer: may });
    expect(await referenced(granted.copy)).toEqual([bookmark.data.item.id]);

    const withheld = await conflict(reach, { writer: may_not });
    expect(await referenced(withheld.copy)).toEqual([]);
  });

  it("announces a conflicted copy's references after its creation and before the original's update", async ({
    signal,
  }) => {
    const target = await note(named("announced"));
    const title = (await client.getItem(target)).data.item.properties
      .title as string;

    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { title: named("announced original"), body: "before" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const id = made.data.item.id;
    trackItem(ctx, id);
    const { version } = made.data.item;
    expect(
      (
        await client.updateItem(id, {
          properties: { body: "the winner's body" },
          version,
        })
      ).ok,
    ).toBe(true);

    const stream = await openEventStream(apiUrl, apiKey);
    try {
      await awaitStreamCursor(stream, signal);
      const resolved = await client.rawRequest<{
        conflict_resolution?: { conflicted_copy_id?: string };
      }>(`/items/${id}?conflict=auto`, {
        method: "PATCH",
        body: { properties: { body: `[[${title}]]` }, version },
      });
      expect(resolved.ok, JSON.stringify(resolved.error)).toBe(true);
      const copy = resolved.data.conflict_resolution?.conflicted_copy_id ?? "";
      trackItem(ctx, copy);
      const { events } = await collectUntil(
        stream,
        (seen) =>
          seen.some(
            (e) =>
              e.event === "item.updated" &&
              (e.data as { item?: { id?: string } }).item?.id === id,
          ),
        `item.updated for ${id}`,
        signal,
      );
      const order = events.flatMap((e) => {
        const data = e.data as {
          item?: { id: string };
          edge?: { from_id: string; edge_type: string; to_id: string };
        };
        if (e.event === "edge.created" && data.edge?.from_id === copy)
          return [`${data.edge.edge_type} ${data.edge.to_id}`];
        if (e.event === "item.created" && data.item?.id === copy)
          return ["copy created"];
        if (e.event === "item.updated" && data.item?.id === id)
          return ["original updated"];
        return [];
      });
      expect(order[0]).toBe("copy created");
      expect(order.at(-1)).toBe("original updated");
      expect(order.slice(1, -1).sort()).toEqual(
        [`derived-from ${id}`, `references ${target}`].sort(),
      );
    } finally {
      await stream.close();
    }
  });

  it("gives a conflicted copy no references edge to an item its body dropped, and keeps an edge no body names and one of another type", async () => {
    const [dropped, kept, unnamed] = await Promise.all([
      note(named("dropped")),
      note(named("kept")),
      note(named("unnamed")),
    ]);
    const [droppedTitle, keptTitle] = await Promise.all([
      titleOf(dropped),
      titleOf(kept),
    ]);

    const { original, copy } = await staleCopy({
      base: `[[${droppedTitle}]] and [[${keptTitle}]]`,
      winner: `[[${droppedTitle}]] and [[${keptTitle}]] and more`,
      loser: `only [[${keptTitle}]] now`,
      edges: [
        { type: "references", to: dropped },
        { type: "references", to: kept },
        { type: "references", to: unnamed },
        { type: "about", to: dropped },
      ],
    });

    // The witnesses: the edge the body still names, the one no body names and
    // the one of another type to the dropped item are all inherited.
    expect(await typed(copy, "references")).toEqual([kept, unnamed].sort());
    expect(await typed(copy, "about")).toEqual([dropped]);
    expect(await typed(original, "references")).toEqual(
      [dropped, kept, unnamed].sort(),
    );
  });

  it("gives a conflicted copy no references edge to an item the other writer's body linked and its own does not name", async () => {
    const [shared, added] = await Promise.all([
      note(named("shared")),
      note(named("added")),
    ]);
    const [sharedTitle, addedTitle] = await Promise.all([
      titleOf(shared),
      titleOf(added),
    ]);

    const { copy } = await staleCopy({
      base: `[[${sharedTitle}]]`,
      winner: `[[${sharedTitle}]] and [[${addedTitle}]]`,
      loser: `[[${sharedTitle}]] edited`,
      edges: [
        { type: "references", to: shared },
        { type: "references", to: added },
      ],
    });

    expect(await typed(copy, "references")).toEqual([shared]);
  });

  it("gives a conflicted copy no references edge to an item the other writer's body dropped while the original still holds its edge", async () => {
    const [shared, gone] = await Promise.all([
      note(named("shared")),
      note(named("gone")),
    ]);
    const [sharedTitle, goneTitle] = await Promise.all([
      titleOf(shared),
      titleOf(gone),
    ]);

    const { original, copy } = await staleCopy({
      base: `[[${goneTitle}]] and [[${sharedTitle}]]`,
      winner: `[[${sharedTitle}]]`,
      loser: `[[${sharedTitle}]] edited`,
      edges: [
        { type: "references", to: gone },
        { type: "references", to: shared },
      ],
    });

    expect(await typed(copy, "references")).toEqual([shared]);
    expect(await typed(original, "references")).toEqual([gone, shared].sort());
  });

  it("links a conflicted copy by the path or file name of a placed file, with or without its extension", async () => {
    const into = await folder();
    const forms = ["path", "path-bare", "name", "name-bare"].map(slug);
    const placed = await Promise.all(
      forms.map(async (stem) => {
        const item = await note(named("placed"));
        await place(item, into, `Work/${stem}.md`);
        return item;
      }),
    );
    const [path, pathBare, name, nameBare] = forms;

    const { copy } = await conflict(
      [
        `[[Work/${path}.md]]`,
        `[[work/${pathBare!.toUpperCase()}]]`,
        `[[${name}.MD]]`,
        `[[${nameBare}#a part|shown]]`,
      ].join("\n"),
    );

    expect(await typed(copy, "references")).toEqual(placed.sort());
  });

  it("does not link a conflicted copy to a title a placed file's name also answers, or to a name two placed files answer", async () => {
    const into = await folder();
    const shared = slug("shared");
    const titled = await note(shared);
    const twin = slug("twin");
    const first = await note(named("first"));
    await place(first, into, `one/${twin}.md`);
    const body = `[[${shared}]] [[${twin}]]`;

    // The witness: each name links while one item answers it.
    const open = await conflict(body);
    expect(await typed(open.copy, "references")).toEqual(
      [titled, first].sort(),
    );

    await place(await note(named("filed")), into, `${shared}.md`);
    await place(await note(named("second")), into, `two/${twin}.md`);
    const closed = await conflict(`${body} [[one/${twin}]]`);
    expect(await typed(closed.copy, "references")).toEqual([first]);
  });

  it("reads a placed name as the placement stands, through a move, the bin, a restore and its removal", async () => {
    const into = await folder();
    const [old, moved] = [slug("old"), slug("moved")];
    const item = await note(named("moving"));
    const edge = await place(item, into, `${old}.md`);
    const body = `[[${old}]] [[${moved}]]`;
    const linked = async () => typed((await conflict(body)).copy, "references");

    expect(await linked()).toEqual([item]);

    const renamed = await client.updateEdge(edge.id, {
      properties: { path: `deep/${moved}.md` },
      version: edge.version,
    });
    expect(renamed.ok, JSON.stringify(renamed.error)).toBe(true);
    expect(
      await typed((await conflict(`[[${old}]]`)).copy, "references"),
    ).toEqual([]);
    expect(await linked()).toEqual([item]);

    expect((await client.deleteItem(item)).ok).toBe(true);
    expect(await linked()).toEqual([]);
    // A placement in the bin makes no name ambiguous.
    const other = await note(named("other"));
    await place(other, into, `else/${moved}.md`);
    expect(await linked()).toEqual([other]);

    expect((await client.restoreItem(item)).ok).toBe(true);
    expect(await linked()).toEqual([]);

    expect((await client.deleteEdge(edge.id)).ok).toBe(true);
    expect(await linked()).toEqual([other]);
  });

  it("reads a link among the items its original references before any other", async () => {
    const into = await folder();
    const twin = slug("twin");
    const [held, elsewhere] = await Promise.all([note(twin), note(twin)]);
    const byFile = slug("file");
    const filed = await note(named("filed"));
    await place(filed, into, `${byFile}.md`);
    await note(byFile);

    // The witness: neither name reads as one item for an original that references none of them.
    const open = await conflict(`[[${twin}]] [[${byFile}]]`);
    expect(await typed(open.copy, "references")).toEqual([]);

    // Dropping the link drops the edge the original holds to the item it read as.
    const dropped = await conflict("no links now", {
      base: `[[${twin}]] [[${byFile}]]`,
      before: async (original) => {
        await link(original, "references", held);
        await link(original, "references", filed);
      },
    });
    expect(await typed(dropped.copy, "references")).toEqual([]);
    expect(await typed(dropped.original, "references")).toEqual(
      [held, filed].sort(),
    );
    expect(held).not.toBe(elsewhere);
  });

  it("links a conflicted copy to each file its body embeds, by name or path, and to no note", async () => {
    const into = await folder();
    const [titledName, placedName, twinName, attachedName] = [
      "titled",
      "placed",
      "twin",
      "attached",
    ].map((label) => `${slug(label)}.png`);
    const titled = await file(titledName);
    const placed = await file();
    await place(placed, into, `pics/${placedName}`);
    const [near, far] = await Promise.all([file(), file()]);
    await place(near, into, `notes/img/${twinName}`);
    await place(far, into, `other/${twinName}`);
    const [attached, namesake] = await Promise.all([
      file(attachedName),
      file(attachedName),
    ]);
    const word = slug("word");
    await note(word);
    const numberedStem = slug("numbered");
    const numbered = await file(`${numberedStem} (2).png`);
    const missing = `${slug("missing")}.png`;
    const hostPath = `notes/${slug("host")}.md`;
    const before = async (original: string) => {
      await place(original, into, hostPath);
      await link(attached, "attached-to", original);
    };

    const { copy } = await conflict(
      [
        `![[${titledName!.toUpperCase()}]]`,
        `![[${placedName}]]`,
        `![alt](img/${twinName})`,
        `![alt](${numberedStem}%20(2).png)`,
        `![[${attachedName}]]`,
        `![[${word}]]`,
        `![[${word}.md]]`,
        `![[${missing}]]`,
        "![remote](https://example.com/x.png)",
        `\`![[${titledName}]]\``,
      ].join("\n"),
      { before },
    );

    expect(await typed(copy, "references")).toEqual(
      [titled, placed, near, numbered, attached].sort(),
    );
    expect(namesake).not.toBe(attached);

    // Two files answer each bare name, and nothing of the original's picks one.
    const ambiguous = await conflict(`![[${twinName}]] ![[${attachedName}]]`);
    expect(await typed(ambiguous.copy, "references")).toEqual([]);

    const rooted = await conflict(`![alt](/other/${twinName})`, {
      before: async (original) => {
        await place(original, into, `deep/${slug("host")}.md`);
      },
    });
    expect(await typed(rooted.copy, "references")).toEqual([far]);
  });

  it("gives a conflicted copy no references edge to a file its body no longer embeds", async () => {
    const name = `${slug("dropped")}.png`;
    const embedded = await file(name);
    const before = (original: string) => link(original, "references", embedded);

    const kept = await conflict(`![[${name}]] edited`, {
      base: `![[${name}]]`,
      before,
    });
    expect(await typed(kept.copy, "references")).toEqual([embedded]);

    const dropped = await conflict("no embed now", {
      base: `![[${name}]]`,
      before,
    });
    expect(await typed(dropped.copy, "references")).toEqual([]);
  });

  it("reads no placed name for a writer that may not read in-folder edges", async () => {
    const into = await folder();
    const stem = slug("hidden-path");
    const placed = await note(named("placed"));
    await place(placed, into, `${stem}.md`);
    const titled = await note(slug("plain"));
    const body = `[[${stem}]] [[${await titleOf(titled)}]]`;

    const key = async (label: string, edges: Record<string, string>) => {
      const made = await client.createKey({
        label,
        source: `${ctx.source}-${label}`,
        permissions: [],
        type_permissions: { "core.note": "write" },
        edge_permissions: edges as Record<string, "read" | "write">,
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      trackKey(ctx, made.data.id);
      return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
    };
    const reads = await key(slug("reads-folders"), {
      references: "write",
      "in-folder": "read",
    });
    const blind = await key(slug("blind-to-folders"), { references: "write" });

    const witness = await conflict(body, { writer: reads });
    expect(await typed(witness.copy, "references")).toEqual(
      [placed, titled].sort(),
    );
    const without = await conflict(body, { writer: blind });
    expect(await typed(without.copy, "references")).toEqual([titled]);
  });
});
