import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiResponse,
  BulkActionInput,
  BulkActionJob,
  MarfaItem,
  TestContext,
} from "../../client/types.js";
import {
  createHighlight,
  createNote,
  createTask,
} from "../../generators/items.js";
import { collectToSentinel, writeSentinel } from "../../utils/sentinel.js";
import {
  cleanup,
  createTestContext,
  requireApiKey,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { withStreamAtCursor } from "../../utils/stream.js";

let client: MarfaClient;
let provisioner: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "restore-state",
  ));
  provisioner = new MarfaClient({ baseUrl: apiUrl, apiKey: requireApiKey() });
});

afterAll(async () => {
  await cleanup(ctx);
});

type Held = "active" | "archived";

function answered<T>(answer: ApiResponse<T>): T {
  expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
  return answer.data;
}

async function made(
  input: Parameters<MarfaClient["createItem"]>[0],
): Promise<string> {
  const { item } = answered(await client.createItem(input));
  trackItem(ctx, item.id);
  return item.id;
}

const note = (body: string, tags: string[] = []) =>
  made(createNote({ source: ctx.source, properties: { body }, tags }));

const task = (title: string, tags: string[] = []) =>
  made(createTask({ source: ctx.source, properties: { title }, tags }));

const highlight = (text: string) =>
  made(createHighlight({ source: ctx.source, properties: { text } }));

async function link(from_id: string, to_id: string, edge_type: string) {
  answered(await client.createEdge({ from_id, to_id, edge_type }));
}

async function archive(...ids: string[]) {
  for (const id of ids) answered(await client.transitionItem(id, "archived"));
}

async function bin(id: string) {
  answered(await client.deleteItem(id));
}

async function read(id: string): Promise<MarfaItem> {
  return answered(await client.getItem(id, "any")).item;
}

async function statesOf(ids: Iterable<string>) {
  const states: Record<string, string> = {};
  for (const id of ids) states[id] = (await read(id)).state;
  return states;
}

async function job(input: BulkActionInput, signal: AbortSignal) {
  const queued = answered(await client.bulkAction(input)) as BulkActionJob;
  const ended = await client.pollBulkActionToTerminal(queued.id, signal);
  expect(ended.status).toBe("completed");
  return ended;
}

interface Project {
  root: string;
  back: Record<string, Held>;
}

/** Children, a grandchild under each, comments and highlights, each archived beside an active one. */
async function project(tag: string): Promise<Project> {
  const root = await task(`${tag} project`, [tag, `${tag}-root`]);
  const back: Record<string, Held> = {};
  const archived: string[] = [];
  const hold = (id: string, state: Held) => {
    back[id] = state;
    if (state === "archived") archived.push(id);
  };
  for (const state of ["archived", "active"] as const) {
    const child = await note(`${state} child`, [tag]);
    await link(root, child, "parent-of");
    hold(child, state);
    for (const beneath of ["archived", "active"] as const) {
      const grandchild = await note(`${beneath} beneath ${state}`, [tag]);
      await link(child, grandchild, "parent-of");
      hold(grandchild, beneath);
    }
    const comment = await note(`${state} comment`, [tag]);
    await link(comment, root, "comments-on");
    hold(comment, state);
    const reply = await note(`${state} reply`, [tag]);
    await link(reply, comment, "comments-on");
    hold(reply, state);
    const excerpt = await highlight(`${state} highlight`);
    await link(excerpt, root, "excerpt-of");
    hold(excerpt, state);
  }
  await archive(...archived);
  return { root, back };
}

describe("the state an item comes back from the bin to", () => {
  const doors: Record<
    string,
    (tag: string, root: string, signal: AbortSignal) => Promise<unknown>
  > = {
    "POST /items/{id}/restore": async (_tag, root) =>
      answered(await client.restoreItem(root)),
    "a transition": async (_tag, root) =>
      answered(await client.transitionItem(root, "active")),
    "a bulk transition of the parent alone": (tag, _root, signal) =>
      job(
        {
          action: "transition",
          state: "active",
          filter: { tags: [`${tag}-root`], state: "trashed" },
        },
        signal,
      ),
    "a bulk transition that matches the whole bin": async (
      _tag,
      root,
      signal,
    ) => {
      const ended = await job(
        {
          action: "transition",
          state: "active",
          filter: { source: ctx.source, state: "trashed" },
        },
        signal,
      );
      expect(ended.errored).toBe(0);
      expect(ended.succeeded).toBe(ended.matched);
      expect((await read(root)).state).toBe("active");
    },
  };

  const named = Object.keys(doors);
  it.for(named)(
    "is the one it had when its parent or host took it, at every depth, by %s, on the item and on its item.restored",
    { timeout: 90_000 },
    async (door, { signal }) => {
      const tag = `back-${ctx.runId}-${String(named.indexOf(door))}`;
      const { root, back } = await project(tag);
      await bin(root);
      expect(new Set(Object.values(await statesOf(Object.keys(back))))).toEqual(
        new Set(["trashed"]),
      );

      const { events } = await withStreamAtCursor(
        apiUrl,
        apiKey,
        { signal },
        async (stream) => {
          await doors[door]!(tag, root, signal);
          const sentinel = await writeSentinel(apiUrl, apiKey);
          trackItem(ctx, sentinel);
          return collectToSentinel(stream, sentinel, signal);
        },
      );

      expect(await statesOf([root, ...Object.keys(back)])).toEqual({
        [root]: "active",
        ...back,
      });
      const told = events
        .filter((event) => event.event === "item.restored")
        .map((event) => (event.data as { item: MarfaItem }).item)
        .filter((item) => item.id in back);
      expect(told).toHaveLength(Object.keys(back).length);
      expect(
        Object.fromEntries(told.map((item) => [item.id, item.state])),
      ).toEqual(back);
      expect(
        events.filter((event) => event.event === "item.state_changed"),
      ).toHaveLength(door.startsWith("POST") ? 0 : 1);
    },
  );

  it("is in the audit entry of each item a restore or a transition brings back", async () => {
    for (const door of ["restore", "transition"] as const) {
      const root = await task(`audited ${door}`);
      const kept = await note("archived child");
      const plain = await note("active child");
      await link(root, kept, "parent-of");
      await link(root, plain, "parent-of");
      await archive(kept);
      await bin(root);
      answered(
        door === "restore"
          ? await client.restoreItem(root)
          : await client.transitionItem(root, "active"),
      );
      for (const [id, state] of [
        [kept, "archived"],
        [plain, "active"],
      ] as const) {
        const { data } = answered(
          await provisioner.listAudit({ resource_id: id, limit: 1 }),
        );
        expect(data[0], door).toMatchObject({
          action: `item.${door}`,
          resource_id: id,
          details: { from_state: "trashed", to_state: state },
        });
      }
    }
  });

  it("is active for an archived item trashed on its own and restored by its ID", async () => {
    const alone = await note("archived and trashed alone");
    const parent = await task("the parent of an archived child");
    const child = await note("the witness");
    await link(parent, child, "parent-of");
    await archive(alone, child);
    await bin(alone);
    await bin(parent);
    answered(await client.restoreItem(alone));
    answered(await client.restoreItem(parent));
    expect((await read(alone)).state).toBe("active");
    expect((await read(child)).state).toBe("archived");
  });

  it("is active for an archived child restored by its ID while its parent stays in the bin, and as it was for what lies beneath it", async () => {
    const parent = await task("stays in the bin");
    const child = await note("archived child");
    const kept = await note("archived beneath");
    const plain = await note("active beneath");
    await link(parent, child, "parent-of");
    await link(child, kept, "parent-of");
    await link(child, plain, "parent-of");
    await archive(child, kept);
    await bin(parent);

    answered(await client.restoreItem(child));
    expect(await statesOf([parent, child, kept, plain])).toEqual({
      [parent]: "trashed",
      [child]: "active",
      [kept]: "archived",
      [plain]: "active",
    });

    // The next trash keeps the state the item has now, not the one it had before.
    await bin(child);
    answered(await client.restoreItem(child));
    expect((await read(kept)).state).toBe("archived");
    answered(await client.transitionItem(kept, "active"));
    await bin(child);
    answered(await client.restoreItem(child));
    expect((await read(kept)).state).toBe("active");
  });

  it("is as it was for what lies beneath an item restored after the item whose trash took both is purged", async () => {
    const parent = await task("purged");
    const child = await note("beneath the purged");
    const kept = await note("archived beneath");
    const plain = await note("active beneath");
    await link(parent, child, "parent-of");
    await link(child, kept, "parent-of");
    await link(child, plain, "parent-of");
    await archive(kept);
    await bin(parent);
    answered(await client.purgeItem(parent));

    answered(await client.restoreItem(child));
    expect(await statesOf([child, kept, plain])).toEqual({
      [child]: "active",
      [kept]: "archived",
      [plain]: "active",
    });
  });

  it("is the one a late part had when an edge took it to its host in the bin", async () => {
    const host = await task("a host in the bin");
    const kept = await note("archived late comment");
    const below = await note("archived beneath the late comment");
    const plain = await note("active late comment");
    await link(kept, below, "parent-of");
    await archive(kept, below);
    await bin(host);
    await link(kept, host, "comments-on");
    await link(plain, host, "comments-on");
    expect(await statesOf([kept, below, plain])).toEqual({
      [kept]: "trashed",
      [below]: "trashed",
      [plain]: "trashed",
    });

    answered(await client.restoreItem(host));
    expect(await statesOf([kept, below, plain])).toEqual({
      [kept]: "archived",
      [below]: "archived",
      [plain]: "active",
    });
  });

  it("is the one it had for a key that may not read the type of the item whose trash took it", async () => {
    const parent = await task("a type the key does not read");
    const child = await note("beneath the parent");
    const kept = await note("archived beneath");
    await link(parent, child, "parent-of");
    await link(child, kept, "parent-of");
    await archive(kept);
    await bin(parent);

    const minted = answered(
      await client.createKey({
        label: "notes-only",
        source: `${ctx.source}-notes-only`,
        sources: [ctx.source],
        type_permissions: { "core.note": "write" },
        permissions: [],
      }),
    );
    trackKey(ctx, minted.id);
    const notes = new MarfaClient({ baseUrl: apiUrl, apiKey: minted.key });
    expect((await notes.getItem(parent, "any")).ok).toBe(false);
    const held = answered(await notes.getItem(child, "any")).item;
    expect(held.trashed_by_cascade).toBe(true);
    expect(held).not.toHaveProperty("trashed_with");

    answered(await notes.restoreItem(child));
    expect(await statesOf([child, kept])).toEqual({
      [child]: "active",
      [kept]: "archived",
    });
  });
});

describe("a bulk transition out of the bin that matches an item and what its trash took", () => {
  it("brings each back as it was where the children are matched before their parent and fill more than one page of the job", async ({
    signal,
  }) => {
    const tag = `bulk-order-${ctx.runId}`;
    const root = await task("the oldest of them", [tag]);
    // A job works through 100 items in one write.
    const children: string[] = [];
    for (let page = 0; page < 3; page += 1) {
      const sent = answered(
        await client.bulkItems(
          Array.from({ length: 50 }, (_, at) => ({
            type: "core.note",
            source: ctx.source,
            properties: { body: `child ${String(page)}-${String(at)}` },
            tags: [tag],
          })),
        ),
      );
      children.push(...sent.results.map((entry) => entry.id!));
    }
    for (const id of children) trackItem(ctx, id);
    const linked = answered(
      await client.bulkEdges({
        edges: children.map((to_id) => ({
          from_id: root,
          to_id,
          edge_type: "parent-of",
        })),
      }),
    );
    expect(linked.counts.created).toBe(children.length);
    const kept = new Set(children.filter((_, at) => at % 2 === 0));
    for (const id of kept) await archive(id);
    await bin(root);

    const filter = { tags: [tag], state: "trashed" };
    // The witness: the bin lists the parent last.
    const planned = answered(
      await client.bulkAction({
        action: "transition",
        state: "active",
        filter,
        dry_run: true,
      }),
    ) as { ids: string[] };
    expect(planned.ids).toHaveLength(children.length + 1);
    expect(planned.ids.at(-1)).toBe(root);

    const ended = await job(
      { action: "transition", state: "active", filter },
      signal,
    );
    expect([ended.matched, ended.succeeded, ended.errored]).toEqual([
      children.length + 1,
      children.length + 1,
      0,
    ]);
    expect(await statesOf([root, ...children])).toEqual({
      [root]: "active",
      ...Object.fromEntries(
        children.map((id) => [id, kept.has(id) ? "archived" : "active"]),
      ),
    });
  }, 90_000);
});
