// A part is the source of an edge whose type deletes `with-hosts`; its hosts are that edge's targets. Each absence here sits beside the same path producing the thing.
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { createHash } from "node:crypto";
import { MarfaClient } from "../../../client/api.js";
import type {
  BulkActionResponse,
  MarfaItem,
  TestContext,
} from "../../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  trackEdgeType,
  trackView,
  cleanup,
} from "../../../utils/setup.js";
import { createNote } from "../../../generators/items.js";
import { refusedCreate } from "../../../utils/log-head.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("correctness", "edges-parts"));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function note(tag: string, body = `parts-${tag}`): Promise<string> {
  const r = await client.createItem(
    createNote({ source: ctx.source, properties: { body }, tags: [tag] }),
  );
  expect(r.status).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function edge(
  from_id: string,
  to_id: string,
  edge_type: string,
): Promise<string> {
  const r = await client.createEdge({ from_id, to_id, edge_type });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackEdge(ctx, r.data.edge.id);
  return r.data.edge.id;
}

async function stateOf(id: string): Promise<string | undefined> {
  for (const state of ["active", "archived", "trashed"]) {
    const r = await client.listItems({
      source: ctx.source,
      state,
      limit: 500,
    });
    expect(r.status).toBe(200);
    if (r.data.data.some((item) => item.id === id)) return state;
  }
  return undefined;
}

async function trashed(tag: string): Promise<Map<string, MarfaItem>> {
  const r = await client.listItems({
    tags: [tag],
    state: "trashed",
    limit: 100,
  });
  expect(r.status).toBe(200);
  return new Map(r.data.data.map((item) => [item.id, item]));
}

async function del(id: string): Promise<void> {
  const r = await client.deleteItem(id);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
}

async function restore(id: string): Promise<void> {
  const r = await client.restoreItem(id);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
}

async function purge(id: string): Promise<void> {
  const r = await client.purgeItem(id);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
}

describe("a part goes to the bin with its hosts", () => {
  it("stays out while one host is out, goes with the last, and comes back with any", async () => {
    const tag = `parts-two-${ctx.runId}`;
    const part = await note(tag);
    const first = await note(tag);
    const second = await note(tag);
    await edge(part, first, "attached-to");
    await edge(part, second, "attached-to");

    await del(first);
    expect(await stateOf(part)).toBe("active");

    await del(second);
    expect(await stateOf(part)).toBe("trashed");
    const marked = (await trashed(tag)).get(part);
    expect(marked?.trashed_by_cascade).toBe(true);
    expect(marked?.trashed_with).toBe(second);

    await restore(first);
    expect(await stateOf(part)).toBe("active");
    expect(await stateOf(second)).toBe("trashed");
  });

  it("takes a reply with the comment it answers, at every depth, and the part's own children", async () => {
    const tag = `parts-replies-${ctx.runId}`;
    const host = await note(tag);
    const comment = await note(tag);
    const reply = await note(tag);
    const replyToReply = await note(tag);
    const child = await note(tag);
    await edge(comment, host, "comments-on");
    await edge(reply, comment, "comments-on");
    await edge(replyToReply, reply, "comments-on");
    await edge(comment, child, "parent-of");

    await del(host);
    const binned = await trashed(tag);
    for (const id of [comment, reply, replyToReply, child]) {
      expect(binned.has(id), id).toBe(true);
      expect(binned.get(id)?.trashed_with).toBe(host);
    }

    await restore(host);
    for (const id of [host, comment, reply, replyToReply, child]) {
      expect(await stateOf(id), id).toBe("active");
    }
  });

  it("takes the parts a transition into the bin takes, and brings them back on a transition out", async () => {
    const tag = `parts-transition-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, "comments-on");

    expect((await client.transitionItem(host, "trashed")).status).toBe(200);
    expect(await stateOf(part)).toBe("trashed");
    expect((await client.transitionItem(host, "active")).status).toBe(200);
    expect(await stateOf(part)).toBe("active");
  });

  it("brings back with a comment restored on its own the replies its host's trash took", async () => {
    const tag = `parts-reply-alone-${ctx.runId}`;
    const host = await note(tag);
    const comment = await note(tag);
    const reply = await note(tag);
    await edge(comment, host, "comments-on");
    await edge(reply, comment, "comments-on");

    await del(host);
    await restore(comment);
    expect(await stateOf(reply)).toBe("active");
    expect(await stateOf(host)).toBe("trashed");
  });

  it("does not bring back with its host a part trashed on its own", async () => {
    const tag = `parts-alone-${ctx.runId}`;
    const host = await note(tag);
    const alone = await note(tag);
    const taken = await note(tag);
    await edge(alone, host, "attached-to");
    await edge(taken, host, "attached-to");

    await del(alone);
    await del(host);
    await restore(host);
    // The witness: the part the host's trash took comes back.
    expect(await stateOf(taken)).toBe("active");
    expect(await stateOf(alone)).toBe("trashed");
  });

  it("takes a part on a bulk transition into the bin and brings it back on one out", async ({
    signal,
  }) => {
    const tag = `parts-bulk-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(`${tag}-part`);
    await edge(part, host, "attached-to");

    for (const [from, state] of [
      ["active", "trashed"],
      ["trashed", "active"],
    ] as const) {
      const started = await client.bulkAction({
        action: "transition",
        filter: { tags: [tag], source: ctx.source, state: from },
        state,
      });
      expect(started.status, JSON.stringify(started.error)).toBe(202);
      const job = await client.pollBulkActionToTerminal(
        (started.data as { id: string }).id,
        signal,
      );
      expect(job.status).toBe("completed");
      expect(await stateOf(part), state).toBe(state);
    }
  });

  it("names the parts a trash would take in its preview", async () => {
    const tag = `parts-preview-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    const shared = await note(tag);
    const elsewhere = await note(tag);
    await edge(part, host, "attached-to");
    await edge(shared, host, "attached-to");
    await edge(shared, elsewhere, "attached-to");

    const preview = await client.previewItemTrash([host]);
    expect(preview.status).toBe(200);
    expect(preview.data.items[0]?.takes.map((t) => t.id)).toEqual([part]);
    expect(preview.data.count).toBe(2);
  });

  it("plans a part two named hosts share in the preview, its digest and the trash alike", async () => {
    const tag = `parts-shared-${ctx.runId}`;
    const first = await note(tag);
    const second = await note(tag);
    const part = await note(tag);
    await edge(part, first, "attached-to");
    await edge(part, second, "attached-to");

    // The witness: either host alone takes nothing, since the other keeps
    // the part out of the bin.
    const alone = await client.previewItemTrash([first]);
    expect(alone.status).toBe(200);
    expect(alone.data.items[0]?.takes).toEqual([]);
    expect(alone.data.count).toBe(1);

    const preview = await client.previewItemTrash([first, second]);
    expect(preview.status).toBe(200);
    for (const item of preview.data.items) {
      expect(
        item.takes.map((t) => t.id),
        item.id,
      ).toEqual([part]);
      expect(item.count, item.id).toBe(2);
    }
    expect(preview.data.count).toBe(3);

    // A digest of the two hosts alone leaves the part out, so it is not the
    // plan the trash commits.
    const hosts = await client.bulkGet([first, second]);
    expect(hosts.status).toBe(200);
    const hostsOnly = createHash("sha256")
      .update(
        hosts.data.data
          .map((item) => `${item.id}:${String(item.version)}`)
          .sort()
          .join("\n"),
      )
      .digest("hex");
    expect(hostsOnly).not.toBe(preview.data.digest);
    const refused = await client.trashItems([first, second], hostsOnly);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("trash_plan_changed");
    expect(await stateOf(first)).toBe("active");

    const sent = await client.trashItems([first, second], preview.data.digest);
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const binned = await trashed(tag);
    expect([...binned.keys()].sort()).toEqual([first, second, part].sort());
    expect(binned.get(part)?.trashed_by_cascade).toBe(true);
    expect(binned.get(part)?.trashed_with).toBe(first);

    await restore(second);
    expect(await stateOf(part)).toBe("active");
    expect(await stateOf(first)).toBe("trashed");
  });

  it("sends a part named with all its hosts to the bin with them, and one with a host left out on its own", async () => {
    const tag = `parts-named-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    const reply = await note(tag);
    const kept = await note(tag);
    const elsewhere = await note(tag);
    await edge(part, host, "comments-on");
    await edge(reply, part, "comments-on");
    await edge(kept, host, "attached-to");
    await edge(kept, elsewhere, "attached-to");

    const named = [host, reply, part, kept];
    const preview = await client.previewItemTrash(named);
    expect(preview.status).toBe(200);
    const takes = new Map(
      preview.data.items.map((item) => [item.id, item.takes.map((t) => t.id)]),
    );
    expect(takes.get(host)).toEqual([reply, part]);
    expect(takes.get(part)).toEqual([reply]);
    expect(takes.get(kept)).toEqual([]);
    expect(preview.data.count).toBe(4);

    const sent = await client.trashItems(named, preview.data.digest);
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const binned = await trashed(tag);
    for (const id of [part, reply]) {
      expect(binned.get(id)?.trashed_by_cascade, id).toBe(true);
      expect(binned.get(id)?.trashed_with, id).toBe(host);
    }
    expect(binned.has(kept)).toBe(true);
    expect(binned.get(kept)?.trashed_by_cascade ?? false).toBe(false);
    expect(binned.get(kept)?.trashed_with ?? null).toBeNull();

    await restore(host);
    expect(await stateOf(part)).toBe("active");
    expect(await stateOf(reply)).toBe("active");
    expect(await stateOf(kept)).toBe("trashed");
  });

  it("sends a reply named with the comment it answers to the bin with that comment", async () => {
    const tag = `parts-named-reply-${ctx.runId}`;
    const host = await note(tag);
    const comment = await note(tag);
    const reply = await note(tag);
    await edge(comment, host, "comments-on");
    await edge(reply, comment, "comments-on");

    const sent = await client.trashItems([reply, comment]);
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const binned = await trashed(tag);
    expect(binned.has(comment)).toBe(true);
    expect(binned.get(comment)?.trashed_by_cascade ?? false).toBe(false);
    expect(binned.get(reply)?.trashed_with).toBe(comment);

    await restore(comment);
    expect(await stateOf(reply)).toBe("active");
  });

  for (const order of ["part first", "part last"] as const) {
    it(`sends a named part to the bin with a host another named part's children take, ${order}`, async () => {
      const setUp = async (tag: string) => {
        const host = await note(tag);
        const part = await note(tag);
        const named = await note(tag);
        const elsewhere = await note(`${tag}-elsewhere`);
        await edge(part, host, "attached-to");
        await edge(named, elsewhere, "attached-to");
        await edge(named, host, "parent-of");
        return { host, part, named };
      };

      // Witness: `named` alone takes `host`, and `part` with it, and its
      // restore brings both back.
      const alone = await setUp(`parts-named-reached-alone-${ctx.runId}`);
      const one = await client.trashItems([alone.named]);
      expect(one.status, JSON.stringify(one.error)).toBe(200);
      expect(await stateOf(alone.part)).toBe("trashed");
      await restore(alone.named);
      expect(await stateOf(alone.host)).toBe("active");
      expect(await stateOf(alone.part)).toBe("active");

      const tag = `parts-named-reached-${order.replace(" ", "-")}-${ctx.runId}`;
      const { host, part, named } = await setUp(tag);
      const ids = order === "part first" ? [part, named] : [named, part];
      const preview = await client.previewItemTrash(ids);
      expect(preview.status).toBe(200);
      expect(preview.data.count).toBe(3);
      const sent = await client.trashItems(ids, preview.data.digest);
      expect(sent.status, JSON.stringify(sent.error)).toBe(200);
      const binned = await trashed(tag);
      expect(binned.get(named)?.trashed_by_cascade ?? false).toBe(false);
      expect(binned.get(host)?.trashed_with).toBe(named);
      expect(binned.get(part)?.trashed_by_cascade).toBe(true);
      expect(binned.get(part)?.trashed_with).toBe(named);

      await restore(named);
      expect(await stateOf(host)).toBe("active");
      expect(await stateOf(part)).toBe("active");
    });
  }

  it("takes a part two hosts share on a bulk transition into the bin that matches both", async ({
    signal,
  }) => {
    const tag = `parts-bulk-shared-${ctx.runId}`;
    const first = await note(tag);
    const second = await note(tag);
    const part = await note(`${tag}-part`);
    await edge(part, first, "attached-to");
    await edge(part, second, "attached-to");

    const started = await client.bulkAction({
      action: "transition",
      filter: { tags: [tag], source: ctx.source, state: "active" },
      state: "trashed",
    });
    expect(started.status, JSON.stringify(started.error)).toBe(202);
    const job = await client.pollBulkActionToTerminal(
      (started.data as { id: string }).id,
      signal,
    );
    expect(job.status).toBe("completed");
    expect(await stateOf(part)).toBe("trashed");
    const marked = (await trashed(`${tag}-part`)).get(part);
    expect(marked?.trashed_by_cascade).toBe(true);
    expect([first, second]).toContain(marked?.trashed_with);
  });

  it("bins nothing when an edge is removed, even the last to a host out of the bin", async () => {
    const tag = `parts-unlink-${ctx.runId}`;
    const part = await note(tag);
    const binnedHost = await note(tag);
    const liveHost = await note(tag);
    await edge(part, binnedHost, "attached-to");
    const live = await edge(part, liveHost, "attached-to");
    await del(binnedHost);
    expect(await stateOf(part)).toBe("active");

    expect((await client.deleteEdge(live)).status).toBe(200);
    expect(await stateOf(part)).toBe("active");
  });

  it("changes nothing when a host is archived", async () => {
    const tag = `parts-archive-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, "comments-on");

    expect((await client.transitionItem(host, "archived")).status).toBe(200);
    expect(await stateOf(part)).toBe("active");
    const listed = await client.listItems({
      tags: [tag],
      filter: "part eq true",
    });
    expect(listed.data.data.map((i) => i.id)).toEqual([part]);
  });

  it("treats a registered edge type that declares with-hosts as a shipped one", async () => {
    const tag = `parts-registered-${ctx.runId}`;
    const id = `mock.part-of.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      id,
      label: "Part of",
      cardinality: "many-to-many",
      from_type_constraints: ["*"],
      to_type_constraints: ["*"],
      cascade_on_delete: "with-hosts",
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    trackEdgeType(ctx, id);
    expect(registered.data.cascade_on_delete).toBe("with-hosts");

    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, id);
    await del(host);
    expect(await stateOf(part)).toBe("trashed");
    await restore(host);
    expect(await stateOf(part)).toBe("active");
  });
});

describe("a late part", () => {
  it("is accepted to a host in the bin and goes to the bin in the same write", async () => {
    const tag = `parts-late-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await del(host);

    // The witness: an edge of another type to the same host is refused.
    const about = await client.createEdge({
      from_id: part,
      to_id: host,
      edge_type: "about",
    });
    expect(about.status).toBe(404);

    await edge(part, host, "attached-to");
    expect(await stateOf(part)).toBe("trashed");
    expect((await trashed(tag)).get(part)?.trashed_with).toBe(host);

    await restore(host);
    expect(await stateOf(part)).toBe("active");
  });

  it("stays out of the bin while it has a host out of the bin", async () => {
    const tag = `parts-late-live-${ctx.runId}`;
    const binned = await note(tag);
    const live = await note(tag);
    const part = await note(tag);
    await edge(part, live, "attached-to");
    await del(binned);

    await edge(part, binned, "attached-to");
    expect(await stateOf(part)).toBe("active");
  });

  it("is refused from a from item in the bin", async () => {
    const tag = `parts-late-source-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await del(part);
    const r = await client.createEdge({
      from_id: part,
      to_id: host,
      edge_type: "attached-to",
    });
    expect(r.status).toBe(404);
    expect(r.error?.error.code).toBe("item_not_found");
  });

  it("arriving later, as an offline write syncs, behaves the same at every door", async () => {
    const tag = `parts-late-doors-${ctx.runId}`;
    const host = await note(tag);
    await del(host);

    const created = await client.createItem(
      createNote({
        source: ctx.source,
        properties: { body: "late inline" },
        tags: [tag],
        edges: { "comments-on": [host] },
      }),
    );
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackItem(ctx, created.data.item.id);
    expect(await stateOf(created.data.item.id)).toBe("trashed");

    const updated = await note(tag);
    const patch = await client.updateItem(updated, {
      edges: { "attached-to": [host] },
      version: 1,
    });
    expect(patch.status, JSON.stringify(patch.error)).toBe(200);
    expect(await stateOf(updated)).toBe("trashed");

    const bulk = await note(tag);
    const sent = await client.bulkEdges({
      edges: [{ from_id: bulk, to_id: host, edge_type: "attached-to" }],
    });
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    expect(sent.data.results[0]?.outcome).toBe("created");
    expect(await stateOf(bulk)).toBe("trashed");

    const moved = await note(tag);
    const elsewhere = await note(tag);
    const id = await edge(moved, elsewhere, "comments-on");
    const read = await client.getEdge(id);
    const move = await client.updateEdge(id, {
      to_id: host,
      version: read.data.edge.version,
    });
    expect(move.status, JSON.stringify(move.error)).toBe(200);
    expect(await stateOf(moved)).toBe("trashed");

    await restore(host);
    for (const part of [created.data.item.id, updated, bulk, moved]) {
      expect(await stateOf(part), part).toBe("active");
    }
  });
});

describe("a purge of a host", () => {
  it("purges a part it leaves with no host, at every depth", async () => {
    const tag = `parts-purge-${ctx.runId}`;
    const host = await note(tag);
    const comment = await note(tag);
    const reply = await note(tag);
    await edge(comment, host, "comments-on");
    await edge(reply, comment, "comments-on");
    await del(host);

    await purge(host);
    for (const id of [comment, reply]) {
      expect((await client.purgeItem(id)).status, id).toBe(404);
      expect(await stateOf(id), id).toBeUndefined();
    }
  });

  it("keeps a part whose other host is in the bin, which a restore of that host brings back", async () => {
    const tag = `parts-purge-one-${ctx.runId}`;
    const part = await note(tag);
    const first = await note(tag);
    const second = await note(tag);
    await edge(part, first, "attached-to");
    await edge(part, second, "attached-to");
    await del(first);
    await del(second);

    await purge(first);
    expect(await stateOf(part)).toBe("trashed");
    await restore(second);
    expect(await stateOf(part)).toBe("active");
  });

  it("leaves in the bin a part trashed on its own", async () => {
    const tag = `parts-purge-alone-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, "attached-to");
    await del(part);
    await del(host);

    await purge(host);
    expect(await stateOf(part)).toBe("trashed");
  });

  it("counts a part a bulk purge took with its host, and is not refused for it", async ({
    signal,
  }) => {
    const tag = `parts-bulk-purge-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, "attached-to");
    await del(host);

    const started = await client.bulkAction({
      action: "purge",
      filter: { tags: [tag], source: ctx.source, state: "trashed" },
      confirm: "PURGE",
    });
    expect(started.status, JSON.stringify(started.error)).toBe(202);
    const job = await client.pollBulkActionToTerminal(
      (started.data as { id: string }).id,
      signal,
    );
    expect(job.status).toBe("completed");
    expect(job.errored).toBe(0);
    for (const id of [host, part]) {
      expect(await stateOf(id), id).toBeUndefined();
    }
  });
});

describe("a cycle of parts", () => {
  it("is refused across attached-to and comments-on", async () => {
    const tag = `parts-cycle-${ctx.runId}`;
    const a = await note(tag);
    const b = await note(tag);
    const c = await note(tag);
    await edge(a, b, "comments-on");
    await edge(b, c, "attached-to");

    const refused = await client.createEdge({
      from_id: c,
      to_id: a,
      edge_type: "attached-to",
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("edge_cycle");
    expect(refused.error?.error.details).toEqual(
      refusedCreate({ edge_type: "attached-to", from_id: c, to_id: a }),
    );

    // The witness: the same edge to an item outside the chain lands.
    await edge(c, await note(tag), "attached-to");
  });
});

describe("the part filter term", () => {
  it("selects parts with a host out of the bin on GET /items, stats, a saved view and a bulk filter", async () => {
    const tag = `parts-filter-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    const orphaned = await note(tag);
    const binnedHost = await note(tag);
    await edge(part, host, "attached-to");
    await edge(orphaned, binnedHost, "comments-on");
    await del(binnedHost);
    await restore(orphaned);

    const ids = async (filter: string) => {
      const r = await client.listItems({ tags: [tag], filter, limit: 100 });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return r.data.data.map((item) => item.id).sort();
    };
    expect(await ids("part eq true")).toEqual([part]);
    const rest = [host, orphaned].sort();
    expect(await ids("part eq false")).toEqual(rest);
    expect(await ids("part neq true")).toEqual(rest);

    const stats = await client.rawRequest<Record<string, number>>(
      `/items/stats?tags=${tag}&filter=${encodeURIComponent("part eq true")}`,
    );
    expect(stats.status).toBe(200);
    expect(stats.data).toEqual({ active: 1 });

    const view = await client.createView({
      title: "Parts",
      query: { filter: `part eq false AND tags contains "${tag}"` },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    trackView(ctx, view.data.item.id);
    const listed = await client.listViewItems(view.data.item.id);
    expect(listed.status).toBe(200);
    expect(listed.data.data.map((item) => item.id).sort()).toEqual(rest);

    const bulk = await client.bulkAction({
      action: "update_tags",
      add: [`${tag}-probe`],
      filter: { tags: [tag], filter: "part eq true" },
      dry_run: true,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect((bulk.data as BulkActionResponse).ids).toEqual([part]);
  });

  it("takes in with true or false as eq does, alone and inside a group", async () => {
    const tag = `parts-in-${ctx.runId}`;
    const host = await note(tag);
    const part = await note(tag);
    await edge(part, host, "attached-to");

    const ids = async (filter: string) => {
      const r = await client.listItems({ tags: [tag], filter, limit: 100 });
      expect(r.status, `${filter}: ${JSON.stringify(r.error)}`).toBe(200);
      return r.data.data.map((item) => item.id).sort();
    };
    expect(await ids("part in [true]")).toEqual([part]);
    expect(await ids("part in [false]")).toEqual([host]);
    expect(await ids("part in [true, false]")).toEqual([host, part].sort());
    expect(
      await ids(
        `(part in [true] OR tags in ["nobody"]) AND tags contains "${tag}"`,
      ),
    ).toEqual([part]);
  });

  it("refuses any other operator or value with a validation error", async () => {
    for (const filter of [
      "part gt true",
      'part eq "yes"',
      "part eq null",
      "part contains true",
      'part in ["yes"]',
      "part in [true, null]",
    ]) {
      const r = await client.listItems({ filter });
      expect(r.status, filter).toBe(400);
      expect(r.error?.error.code, filter).toBe("validation_error");
    }
  });
});
