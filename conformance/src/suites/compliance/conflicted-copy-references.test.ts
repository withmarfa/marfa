import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { openEventStream } from "../../utils/sse.js";
import { awaitStreamCursor, collectUntil } from "../../utils/stream.js";

/**
 * A conflicted copy holds the body of the write that lost, so the items that
 * body names are linked to the copy as they would be to any item that holds
 * it. No client queues those edges: the owner never wrote the copy directly.
 */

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

/**
 * Writes a stale body over a fresh note, which the server resolves into a
 * conflicted copy that holds the stale body.
 */
async function conflict(
  body: string,
  options: { title?: string; writer?: MarfaClient } = {},
): Promise<{ original: string; copy: string }> {
  const title = options.title ?? named("original");
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title, body: "before" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const original = made.data.item.id;
  trackItem(ctx, original);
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
    body: { properties: { body }, version },
  });
  expect(resolved.ok, JSON.stringify(resolved.error)).toBe(true);
  const copy = resolved.data.conflict_resolution?.conflicted_copy_id ?? "";
  expect(copy).not.toBe("");
  trackItem(ctx, copy);
  return { original, copy };
}

/** The items the copy holds a `references` edge to, sorted. */
async function referenced(copy: string): Promise<string[]> {
  const edges = await client.listItemEdges(copy, { edge_type: "references" });
  expect(edges.ok, JSON.stringify(edges.error)).toBe(true);
  return edges.data.data.map((edge) => edge.to_id).sort();
}

describe("a conflicted copy's references", () => {
  it("links the copy to each item its body names, once, by title, id, alias and heading", async () => {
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
    // The link to the original is the server's own and stays beside them.
    const derived = await client.listItemEdges(copy, {
      edge_type: "derived-from",
    });
    expect(derived.data.data).toHaveLength(1);
    trackEdge(ctx, derived.data.data[0]!.id);
  });

  it("links the copy to nothing a link in code, a comment or a heading, or a name that names no item, names", async () => {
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

    // The name that named no item links once an item answers to it.
    const arrived = await note(late);
    const afterwards = await conflict(`[[${late}]]`);
    expect(await referenced(afterwards.copy)).toEqual([arrived]);
  });

  it("links the copy to nothing a name that names more than one item names, whole or in part", async () => {
    const pair = named("pair");
    const first = await note(pair);
    const whole = named("whole");
    const part = await note(whole);

    const witness = await conflict(`[[${pair}]] and [[${whole}#part]]`);
    expect(await referenced(witness.copy)).toEqual([first, part].sort());

    await note(pair);
    // A heading's text is also a title, so the link is no longer only the
    // name before it.
    await note(`${whole}#part`);
    const ambiguous = await conflict(`[[${pair}]] and [[${whole}#part]]`);
    expect(await referenced(ambiguous.copy)).toEqual([]);
  });

  it("links the copy to its original by id, and not by the title the two share", async () => {
    const title = named("shared title");
    const probe = await conflict("a body that names nothing", { title });
    // The witness: the original is linkable from a copy, by its id.
    const byId = await conflict(`[[${probe.original}]]`, { title });
    expect(await referenced(byId.copy)).toEqual([probe.original]);

    const byTitle = await conflict(`[[${title}]]`, { title });
    expect(await referenced(byTitle.copy)).toEqual([]);
  });

  it("links the copy to no item in the bin, and to none its writer may not read", async () => {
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
      .concat([bookmark.data.item.id, task.data.item.id].map((id) => `[[${id}]]`))
      .join(" ");

    // The witness: a writer holding the edge grant and read on the target.
    const granted = await conflict(reach, { writer: may });
    expect(await referenced(granted.copy)).toEqual([bookmark.data.item.id]);

    const withheld = await conflict(reach, { writer: may_not });
    expect(await referenced(withheld.copy)).toEqual([]);
  });

  it("announces each of the copy's references after the copy's create and before the original's update", async ({
    signal,
  }) => {
    const target = await note(named("announced"));
    const title = (await client.getItem(target)).data.item.properties
      .title as string;
    const original = await conflict("a first body, to read the copy's title", {
      title: named("announced original"),
    });
    expect(original.copy).not.toBe("");

    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { title: named("announcing original"), body: "before" },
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
});
