import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse, TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  trackEdgeType,
  trackKey,
  trackView,
  cleanup,
} from "../../utils/setup.js";
import {
  createBookmark,
  createNote,
  createTask,
  generateId,
} from "../../generators/items.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "edge-permissions",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function makeKey(
  label: string,
  opts: {
    type_permissions: Record<string, string>;
    edge_permissions?: Record<string, string>;
    permissions?: readonly string[];
  },
): Promise<{ key: string; id: string }> {
  const resp = await client.createKey({
    label,
    source: `${ctx.source}-${label}`,
    type_permissions: opts.type_permissions,
    edge_permissions: opts.edge_permissions,
    permissions: opts.permissions ?? [],
  });
  expect(resp.ok).toBe(true);
  trackKey(ctx, resp.data.id);
  return { key: resp.data.key, id: resp.data.id };
}

async function scopedItem(c: MarfaClient, label: string): Promise<string> {
  const r = await c.createItem(
    createNote({ properties: { body: `ep-${label}` } }),
  );
  expect(r.ok).toBe(true);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

describe("per-edge-type permissions", () => {
  it("dual-gate: from item type write + edge-type write required", async () => {
    const noEdgeScope = await makeKey("no-edge-scope", {
      type_permissions: { "*": "write" },
    });
    const noEdgeClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: noEdgeScope.key,
    });

    const a = await scopedItem(noEdgeClient, "a");
    const b = await scopedItem(noEdgeClient, "b");

    const r1 = await noEdgeClient.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "about",
    });
    expect(r1.ok).toBe(false);
    expect(r1.status).toBe(403);
    expect(r1.error?.error.code).toBe("edge_type_not_permitted");

    const noTypeScope = await makeKey("no-type-scope", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { about: "write" },
    });
    const noTypeClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: noTypeScope.key,
    });

    const r2 = await noTypeClient.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "about",
    });
    expect(r2.ok).toBe(false);
    expect(r2.status).toBe(403);
    expect(r2.error?.error.code).toBe("type_not_permitted");

    const bothScopes = await makeKey("both-scopes", {
      type_permissions: { "*": "write" },
      edge_permissions: { about: "write" },
    });
    const bothClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: bothScopes.key,
    });
    const a2 = await scopedItem(bothClient, "a2");
    const b2 = await scopedItem(bothClient, "b2");
    const r3 = await bothClient.createEdge({
      from_id: a2,
      to_id: b2,
      edge_type: "about",
    });
    expect(r3.ok).toBe(true);
    trackEdge(ctx, r3.data.edge.id);
  });

  it("a key holding every edge type creates any edge", async () => {
    const a = await scopedItem(client, "adm-a");
    const b = await scopedItem(client, "adm-b");

    const r = await client.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "parent-of",
    });
    expect(r.ok).toBe(true);
    trackEdge(ctx, r.data.edge.id);
  });

  it("narrow scope: key with edge.about:write cannot create parent-of edges", async () => {
    const narrow = await makeKey("narrow-about-only", {
      type_permissions: { "*": "write" },
      edge_permissions: { about: "write" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const a = await scopedItem(narrowClient, "narrow-a");
    const b = await scopedItem(narrowClient, "narrow-b");

    const about = await narrowClient.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "about",
    });
    expect(about.ok).toBe(true);
    trackEdge(ctx, about.data.edge.id);

    const po = await narrowClient.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "parent-of",
    });
    expect(po.ok).toBe(false);
    expect(po.status).toBe(403);
    expect(po.error?.error.code).toBe("edge_type_not_permitted");
  });

  it("wildcard edge_permissions: edge.*:write creates any edge type", async () => {
    const wild = await makeKey("wildcard", {
      type_permissions: { "*": "write" },
      edge_permissions: { "*": "write" },
    });
    const wildClient = new MarfaClient({ baseUrl: apiUrl, apiKey: wild.key });

    const a = await scopedItem(wildClient, "w-a");

    for (const edgeType of [
      "about",
      "parent-of",
      "derived-from",
      "attached-to",
    ]) {
      const target = await scopedItem(wildClient, `w-t-${edgeType}`);
      const r = await wildClient.createEdge({
        from_id: a,
        to_id: target,
        edge_type: edgeType,
      });
      expect(r.ok).toBe(true);
      trackEdge(ctx, r.data.edge.id);
    }
  });

  it("trashed from item: PATCH/DELETE edge still gated on from item type", async () => {
    const fromType = `user.evaluator-edgefrom-${ctx.runId}`;
    const toType = `user.evaluator-edgeto-${ctx.runId}`;
    await client.registerType({
      id: fromType,
      fields: { title: { type: "string", required: true } },
    });
    await client.registerType({
      id: toType,
      fields: { title: { type: "string", required: true } },
    });

    const srcResp = await client.createItem({
      type: fromType,
      properties: { title: "src" },
      source: ctx.source,
    });
    expect(srcResp.ok).toBe(true);
    trackItem(ctx, srcResp.data.item.id);

    const tgtResp = await client.createItem({
      type: toType,
      properties: { title: "tgt" },
      source: ctx.source,
    });
    expect(tgtResp.ok).toBe(true);
    trackItem(ctx, tgtResp.data.item.id);

    const edge = await client.createEdge({
      from_id: srcResp.data.item.id,
      to_id: tgtResp.data.item.id,
      edge_type: "about",
    });
    expect(edge.ok).toBe(true);
    trackEdge(ctx, edge.data.edge.id);

    const trash = await client.deleteItem(srcResp.data.item.id);
    expect(trash.ok).toBe(true);

    // Key scoped to the TARGET type only (plus edge.about read/write so the
    // dual-gate on edge-type isn't what denies). No access to source type.
    const targetOnly = await makeKey("target-only", {
      type_permissions: { [toType]: "write" },
      edge_permissions: { about: "write" },
    });
    const targetOnlyClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: targetOnly.key,
    });

    const patch = await targetOnlyClient.updateEdge(edge.data.edge.id, {
      properties: { note: "should not land" },
      version: edge.data.edge.version,
    });
    expect(patch.ok).toBe(false);
    expect(patch.status).toBe(404);
    expect(patch.error?.error.code).toBe("edge_not_found");

    const del = await targetOnlyClient.deleteEdge(edge.data.edge.id);
    expect(del.ok).toBe(false);
    expect(del.status).toBe(404);
    expect(del.error?.error.code).toBe("edge_not_found");

    const sourceReader = await makeKey("source-reader", {
      type_permissions: { [fromType]: "read", [toType]: "write" },
      edge_permissions: { about: "write" },
    });
    const sourceReaderClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: sourceReader.key,
    });
    const refusedPatch = await sourceReaderClient.updateEdge(
      edge.data.edge.id,
      {
        properties: { note: "should not land" },
        version: edge.data.edge.version,
      },
    );
    expect(refusedPatch.status).toBe(403);
    expect(refusedPatch.error?.error.code).toBe("type_not_permitted");
    const refusedDel = await sourceReaderClient.deleteEdge(edge.data.edge.id);
    expect(refusedDel.status).toBe(403);
    expect(refusedDel.error?.error.code).toBe("type_not_permitted");

    const sourceOnly = await makeKey("source-only", {
      type_permissions: { [fromType]: "write", [toType]: "read" },
      edge_permissions: { about: "write" },
    });
    const sourceOnlyClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: sourceOnly.key,
    });

    const patchOk = await sourceOnlyClient.updateEdge(edge.data.edge.id, {
      properties: { note: "ok" },
      version: edge.data.edge.version,
    });
    expect(patchOk.ok).toBe(true);

    const delOk = await sourceOnlyClient.deleteEdge(edge.data.edge.id);
    expect(delOk.ok).toBe(true);
  });

  it("edge read scope: key with edge.about:read can list but not write", async () => {
    const source = await scopedItem(client, "read-src");
    const target = await scopedItem(client, "read-tgt");
    const edge = await client.createEdge({
      from_id: source,
      to_id: target,
      edge_type: "about",
    });
    expect(edge.ok).toBe(true);
    trackEdge(ctx, edge.data.edge.id);

    // Write on every item type, so the refusal below can only come from the
    // edge map: the source-type gate runs first and would answer instead.
    const readOnly = await makeKey("read-only-edge", {
      type_permissions: { "*": "write" },
      edge_permissions: { about: "read" },
    });
    const readClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: readOnly.key,
    });

    const list = await readClient.listItemEdges(source, { edge_type: "about" });
    expect(list.ok).toBe(true);
    expect(list.data.data.some((e) => e.id === edge.data.edge.id)).toBe(true);

    const write = await readClient.createEdge({
      from_id: source,
      to_id: target,
      edge_type: "about",
    });
    expect(write.ok).toBe(false);
    expect(write.status).toBe(403);
    expect(write.error?.error.code).toBe("edge_type_not_permitted");
  });

  it("an edge type granted write is readable without a read entry", async () => {
    const source = await scopedItem(client, "wr-src");
    const target = await scopedItem(client, "wr-tgt");
    const edge = await client.createEdge({
      from_id: source,
      to_id: target,
      edge_type: "about",
    });
    expect(edge.ok).toBe(true);
    trackEdge(ctx, edge.data.edge.id);

    const writer = await makeKey("write-edge-reader", {
      type_permissions: { "*": "read" },
      edge_permissions: { about: "write" },
    });
    const writerClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: writer.key,
    });
    const fetched = await writerClient.getEdge(edge.data.edge.id);
    expect(fetched.ok).toBe(true);
    const list = await writerClient.listItemEdges(source, {
      edge_type: "about",
    });
    expect(list.ok).toBe(true);
    expect(list.data.data.some((e) => e.id === edge.data.edge.id)).toBe(true);

    // The witness: a map naming another edge type leaves the same edge out.
    const other = await makeKey("write-other-edge", {
      type_permissions: { "*": "read" },
      edge_permissions: { "parent-of": "write" },
    });
    const otherClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: other.key,
    });
    const hidden = await otherClient.listItemEdges(source, {
      edge_type: "about",
    });
    expect(hidden.ok).toBe(true);
    expect(hidden.data.data.some((e) => e.id === edge.data.edge.id)).toBe(
      false,
    );
  });
});

describe("the edge listing answers only what the credential may read", () => {
  it("drops an edge whose from item is a type the credential cannot read", async () => {
    const edgeType = `mock.disclosure.src.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id: edgeType,
      cardinality: "many-to-many",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, edgeType);

    const target = await scopedItem(client, "disclosure-target");
    const readableSource = await scopedItem(client, "disclosure-readable");
    const hidden = await client.createItem(
      createBookmark({ properties: { title: "ep-disclosure-hidden" } }),
    );
    expect(hidden.ok, JSON.stringify(hidden.error)).toBe(true);
    trackItem(ctx, hidden.data.item.id);

    const readableEdge = await client.createEdge({
      from_id: readableSource,
      to_id: target,
      edge_type: edgeType,
    });
    expect(readableEdge.ok, JSON.stringify(readableEdge.error)).toBe(true);
    trackEdge(ctx, readableEdge.data.edge.id);
    const hiddenEdge = await client.createEdge({
      from_id: hidden.data.item.id,
      to_id: target,
      edge_type: edgeType,
    });
    expect(hiddenEdge.ok, JSON.stringify(hiddenEdge.error)).toBe(true);
    trackEdge(ctx, hiddenEdge.data.edge.id);

    // Reads notes and not bookmarks, and holds every edge type, so what
    // the listing drops can only be the source item's type.
    const narrow = await makeKey("disclosure-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const page = await narrowClient.listEdges({
      edge_type: edgeType,
      limit: 100,
    });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    const ids = page.data.data.map((e) => e.id);
    // The witness sits beside the absence rather than after it: the same
    // page carries the edge this credential may read, so the edge that is
    // missing is missing because of the gate and not because the filter,
    // the page size or the edge type kept everything out.
    expect(
      ids,
      "the credential could not see an edge whose source it may read, so the listing refused more than the gate asks",
    ).toContain(readableEdge.data.edge.id);
    expect(
      ids,
      "the listing disclosed an edge whose source is a type this credential may not read",
    ).not.toContain(hiddenEdge.data.edge.id);

    // And the edge is really there: a credential that may read both types
    // sees both, so what changed is the credential's reach and not the
    // instance's contents.
    const wide = await makeKey("disclosure-wide", {
      type_permissions: { "*": "read" },
      edge_permissions: { "*": "read" },
    });
    const widePage = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: wide.key,
    }).listEdges({ edge_type: edgeType, limit: 100 });
    expect(widePage.ok).toBe(true);
    expect(widePage.data.data.map((e) => e.id).sort()).toEqual(
      [readableEdge.data.edge.id, hiddenEdge.data.edge.id].sort(),
    );
  });

  it("drops an edge of an edge type the credential cannot read", async () => {
    const edgeType = `mock.disclosure.kind.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id: edgeType,
      cardinality: "many-to-many",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, edgeType);

    const source = await scopedItem(client, "kind-src");
    const target = await scopedItem(client, "kind-tgt");
    const edge = await client.createEdge({
      from_id: source,
      to_id: target,
      edge_type: edgeType,
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);

    // Reads every item type, and holds one edge type that is not this one,
    // so what the listing drops can only be the edge type.
    const narrow = await makeKey("kind-narrow", {
      type_permissions: { "*": "read" },
      edge_permissions: { about: "read" },
    });
    const page = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    }).listEdges({ edge_type: edgeType, limit: 100 });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    expect(
      page.data.data.map((e) => e.id),
      "the listing disclosed an edge of a kind this credential may not read",
    ).not.toContain(edge.data.edge.id);

    // The same page under a credential holding the edge type carries it,
    // so the edge exists and the filter is the credential's.
    const wide = await makeKey("kind-wide", {
      type_permissions: { "*": "read" },
      edge_permissions: { "*": "read" },
    });
    const widePage = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: wide.key,
    }).listEdges({ edge_type: edgeType, limit: 100 });
    expect(widePage.ok).toBe(true);
    expect(widePage.data.data.map((e) => e.id)).toContain(edge.data.edge.id);
  });

  it("drops it still when the from item is trashed, which is when a null from item would read as none at all", async () => {
    // The door resolves a trashed source on purpose: a plain read gives null, a null source has no type to refuse, and the refusal would become a disclosure.
    const edgeType = `mock.disclosure.trashed.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id: edgeType,
      cardinality: "many-to-many",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, edgeType);

    const target = await scopedItem(client, "trashed-target");
    const hidden = await client.createItem(
      createBookmark({ properties: { title: "ep-trashed-hidden" } }),
    );
    expect(hidden.ok, JSON.stringify(hidden.error)).toBe(true);
    trackItem(ctx, hidden.data.item.id);
    const edge = await client.createEdge({
      from_id: hidden.data.item.id,
      to_id: target,
      edge_type: edgeType,
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);

    const trashed = await client.deleteItem(hidden.data.item.id);
    expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);

    const narrow = await makeKey("trashed-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });
    expect(
      (await narrowClient.listEdges({ edge_type: edgeType, limit: 100 })).data
        .data,
      "trashing the source item turned the refusal into a disclosure",
    ).toEqual([]);
    expect((await narrowClient.getEdge(edge.data.edge.id)).status).toBe(404);
  });

  it("fills each page of the listing with the edges it may read, though most are dropped, and pages to the end", async () => {
    // A page cut before the gate would come back short or empty with a
    // cursor still to follow; the gate runs first, so every page is full.
    const edgeType = `mock.disclosure.paged.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id: edgeType,
      cardinality: "many-to-many",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, edgeType);

    const target = await scopedItem(client, "paged-target");
    const readable: string[] = [];
    // Four hidden edges between readable ones, so a page cut before the
    // gate would hold nothing.
    for (const [index, kind] of [
      "note",
      "bookmark",
      "bookmark",
      "bookmark",
      "bookmark",
      "note",
      "bookmark",
      "note",
    ].entries()) {
      const source =
        kind === "note"
          ? await scopedItem(client, `paged-src-${String(index)}`)
          : await (async () => {
              const r = await client.createItem(
                createBookmark({
                  properties: { title: `ep-paged-${String(index)}` },
                }),
              );
              expect(r.ok, JSON.stringify(r.error)).toBe(true);
              trackItem(ctx, r.data.item.id);
              return r.data.item.id;
            })();
      const edge = await client.createEdge({
        from_id: source,
        to_id: target,
        edge_type: edgeType,
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      trackEdge(ctx, edge.data.edge.id);
      if (kind === "note") readable.push(edge.data.edge.id);
    }

    const narrow = await makeKey("paged-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const seen: string[] = [];
    const sizes: number[] = [];
    let cursor: string | undefined;
    for (let page = 0; page < 12; page++) {
      const answer = await narrowClient.listEdges({
        edge_type: edgeType,
        limit: 2,
        cursor,
      });
      expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
      seen.push(...answer.data.data.map((e) => e.id));
      sizes.push(answer.data.data.length);
      if (answer.data.next_cursor === null) {
        cursor = undefined;
        break;
      }
      cursor = answer.data.next_cursor ?? undefined;
      expect(
        cursor,
        "the listing says there is more and names no cursor",
      ).toBeDefined();
    }
    expect(
      cursor,
      "the walk ran out of pages before the listing ran out of edges",
    ).toBeUndefined();
    expect(sizes, "a page came back short of the limit").toEqual([2, 1]);
    expect(seen.sort()).toEqual([...readable].sort());
  });
});

describe("the doors under an item answer only what the credential may read", () => {
  async function kind(label: string): Promise<string> {
    const id = `mock.underitem.${label}.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id,
      cardinality: "many-to-many",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    trackEdgeType(ctx, id);
    return id;
  }

  async function hiddenItem(label: string): Promise<string> {
    const r = await client.createItem(
      createBookmark({ properties: { title: `ep-${label}` } }),
    );
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
    trackItem(ctx, r.data.item.id);
    return r.data.item.id;
  }

  async function edge(
    source: string,
    target: string,
    edgeType: string,
  ): Promise<string> {
    const r = await client.createEdge({
      from_id: source,
      to_id: target,
      edge_type: edgeType,
    });
    expect(r.ok, JSON.stringify(r.error)).toBe(true);
    trackEdge(ctx, r.data.edge.id);
    return r.data.edge.id;
  }

  it("leaves an edge of an unreadable kind out of GET /items/{id}/edges", async () => {
    const seen = await kind("out-seen");
    const unseen = await kind("out-unseen");
    const anchor = await scopedItem(client, "outbound-anchor");
    const target = await scopedItem(client, "outbound-target");
    const visibleEdge = await edge(anchor, target, seen);
    const hiddenEdge = await edge(anchor, target, unseen);

    // Reads the anchor's type, so the door's own gate passes, and holds
    // one of the two edge types. What it cannot see can only be the kind
    // of relationship.
    const narrow = await makeKey("underitem-out-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { [seen]: "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const page = await narrowClient.listItemEdges(anchor, { limit: 100 });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    const ids = page.data.data.map((e) => e.id);
    expect(
      ids,
      "the credential could not see an edge of a kind it holds, so the door refuses more than the gate asks",
    ).toContain(visibleEdge);
    expect(
      ids,
      "the door disclosed an edge of a kind this credential may not read",
    ).not.toContain(hiddenEdge);

    // And the edge is really there, so what changed is the credential's
    // reach and not the item's edges.
    const wide = await makeKey("underitem-out-wide", {
      type_permissions: { "*": "read" },
      edge_permissions: { "*": "read" },
    });
    const widePage = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: wide.key,
    }).listItemEdges(anchor, { limit: 100 });
    expect(widePage.ok, JSON.stringify(widePage.error)).toBe(true);
    expect(widePage.data.data.map((e) => e.id).sort()).toEqual(
      [visibleEdge, hiddenEdge].sort(),
    );
  });

  it("leaves an edge with an unreadable from item out of GET /items/{id}/backrefs", async () => {
    const edgeType = await kind("back");
    const anchor = await scopedItem(client, "backref-anchor");
    const readableSource = await scopedItem(client, "backref-readable");
    const hiddenSource = await hiddenItem("backref-hidden");
    const visibleEdge = await edge(readableSource, anchor, edgeType);
    const hiddenEdge = await edge(hiddenSource, anchor, edgeType);

    // Holds every edge type, so what the door leaves out can only be the
    // source item's type — which this door never looked at, because its
    // anchor is the target.
    const narrow = await makeKey("underitem-back-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const page = await narrowClient.listItemBackrefs(anchor, { limit: 100 });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    const ids = page.data.data.map((e) => e.id);
    expect(
      ids,
      "the credential could not see a backref whose source it may read, so the door refuses more than the gate asks",
    ).toContain(visibleEdge);
    expect(
      ids,
      "the door disclosed a relationship whose source is a type this credential may not read",
    ).not.toContain(hiddenEdge);

    const wide = await makeKey("underitem-back-wide", {
      type_permissions: { "*": "read" },
      edge_permissions: { "*": "read" },
    });
    const widePage = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: wide.key,
    }).listItemBackrefs(anchor, { limit: 100 });
    expect(widePage.ok, JSON.stringify(widePage.error)).toBe(true);
    expect(widePage.data.data.map((e) => e.id).sort()).toEqual(
      [visibleEdge, hiddenEdge].sort(),
    );
  });

  it("narrows the edges carried on an item read and on a bulk read", async () => {
    const seen = await kind("hydrate-seen");
    const unseen = await kind("hydrate-unseen");
    const anchor = await scopedItem(client, "hydrate-anchor");
    const target = await scopedItem(client, "hydrate-target");
    const hiddenSource = await hiddenItem("hydrate-hidden-source");
    const readableSource = await scopedItem(client, "hydrate-readable-source");
    const visibleEdge = await edge(anchor, target, seen);
    const hiddenKindEdge = await edge(anchor, target, unseen);
    const hiddenSourceEdge = await edge(hiddenSource, anchor, seen);
    // The inbound witness. Without a backref the narrow credential may
    // read, the block below is empty whatever the gate decides and the
    // absence asserted against it is an absence from nothing.
    const visibleBackref = await edge(readableSource, anchor, seen);

    const narrow = await makeKey("underitem-hydrate-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { [seen]: "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    // The blocks are keyed by edge type, so a block that emptied has to go: an `unseen` key says the item has edges of that kind.
    const read = await narrowClient.getItem(anchor);
    expect(read.ok, JSON.stringify(read.error)).toBe(true);
    const blocks = read.data.item.edges ?? {};
    expect(
      blocks[seen]?.data.map((e) => e.id),
      "the item read dropped an edge of a kind the credential holds",
    ).toContain(visibleEdge);
    expect(
      Object.keys(blocks),
      "the item read named an edge type this credential may not read",
    ).not.toContain(unseen);

    const withBackrefs = await narrowClient.getItemWithBackrefs(anchor);
    expect(withBackrefs.ok, JSON.stringify(withBackrefs.error)).toBe(true);
    const backIds = Object.values(withBackrefs.data.backrefs ?? {}).flatMap(
      (b) => b.data.map((e) => e.id),
    );
    expect(
      backIds,
      "the item read dropped a backref whose source the credential may read",
    ).toContain(visibleBackref);
    expect(
      backIds,
      "the item read disclosed a backref whose source is a type this credential may not read",
    ).not.toContain(hiddenSourceEdge);

    // Narrowed to this file's own items, because the page is capped and the run's instance is shared.
    const listed = await narrowClient.listItems({
      source: ctx.source,
      type: "core.note",
      include: "edges",
      limit: 200,
    });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    const listedBlocks =
      listed.data.data.find((i) => i.id === anchor)?.edges ?? {};
    expect(
      listedBlocks[seen]?.data.map((e) => e.id),
      "the item listing dropped an edge of a kind the credential holds",
    ).toContain(visibleEdge);
    expect(
      Object.keys(listedBlocks),
      "the item listing named an edge type this credential may not read",
    ).not.toContain(unseen);

    const bulk = await narrowClient.bulkGet([anchor], ["edges"]);
    expect(bulk.ok, JSON.stringify(bulk.error)).toBe(true);
    const bulkBlocks = bulk.data.data[0]?.edges ?? {};
    expect(
      bulkBlocks[seen]?.data.map((e) => e.id),
      "the bulk read dropped an edge of a kind the credential holds",
    ).toContain(visibleEdge);
    expect(
      Object.keys(bulkBlocks),
      "the bulk read named an edge type this credential may not read",
    ).not.toContain(unseen);

    // The witness for all three: a credential that may read both types
    // and both kinds sees every edge, so the absences above are the gate.
    const wide = await makeKey("underitem-hydrate-wide", {
      type_permissions: { "*": "read" },
      edge_permissions: { "*": "read" },
    });
    const wideClient = new MarfaClient({ baseUrl: apiUrl, apiKey: wide.key });
    const wideRead = await wideClient.getItemWithBackrefs(anchor);
    expect(wideRead.ok, JSON.stringify(wideRead.error)).toBe(true);
    const wideOut = Object.values(wideRead.data.item.edges ?? {}).flatMap((b) =>
      b.data.map((e) => e.id),
    );
    expect(wideOut.sort()).toEqual([visibleEdge, hiddenKindEdge].sort());
    expect(
      Object.values(wideRead.data.backrefs ?? {})
        .flatMap((b) => b.data.map((e) => e.id))
        .sort(),
    ).toEqual([hiddenSourceEdge, visibleBackref].sort());
  });
  it("fills each page of a per-item door with the edges it may read, though most are dropped, and pages to the end", async () => {
    const edgeType = await kind("paged");
    const target = await scopedItem(client, "paged-target");
    const readable: string[] = [];
    // Inbound edges mostly from items the narrow credential cannot read,
    // with four unreadable ones in a run, so a page of two cut before the
    // gate would land inside it whichever direction the door walks.
    for (const kindOfSource of [
      "note",
      "hidden",
      "hidden",
      "hidden",
      "hidden",
      "note",
      "hidden",
      "note",
    ] as const) {
      const source =
        kindOfSource === "note"
          ? await scopedItem(client, "paged-src")
          : await hiddenItem("paged-src");
      const id = await edge(source, target, edgeType);
      if (kindOfSource === "note") readable.push(id);
    }

    const narrow = await makeKey("underitem-paged-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { "*": "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    const seen: string[] = [];
    const sizes: number[] = [];
    let cursor: string | undefined;
    for (let page = 0; page < 12; page++) {
      const answer = await narrowClient.listItemBackrefs(target, {
        edge_type: edgeType,
        limit: 2,
        cursor,
      });
      expect(answer.ok, JSON.stringify(answer.error)).toBe(true);
      seen.push(...answer.data.data.map((e) => e.id));
      sizes.push(answer.data.data.length);
      if (answer.data.next_cursor === null) {
        cursor = undefined;
        break;
      }
      cursor = answer.data.next_cursor ?? undefined;
      expect(
        cursor,
        "the door says there is more and names no cursor",
      ).toBeDefined();
    }
    expect(
      cursor,
      "the walk ran out of pages before the door ran out of edges",
    ).toBeUndefined();
    expect(sizes, "a page came back short of the limit").toEqual([2, 1]);
    expect(seen.sort()).toEqual([...readable].sort());
  });

  it("refuses a filter term naming a relationship the credential may not read", async () => {
    const seen = await kind("filter-seen");
    const unseen = await kind("filter-unseen");
    const source = await scopedItem(client, "filter-source");
    const target = await scopedItem(client, "filter-target");
    const hiddenSource = await hiddenItem("filter-hidden-source");
    await edge(source, target, seen);
    await edge(source, target, unseen);
    await edge(hiddenSource, target, seen);

    const narrow = await makeKey("underitem-filter-narrow", {
      type_permissions: { "core.note": "read" },
      edge_permissions: { [seen]: "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });

    // The witness, and it comes first: a term naming a kind this
    // credential holds is answered, so the refusals below are about the
    // credential's reach and not about the shorthand being refused
    // outright.
    const allowed = await narrowClient.listItems({
      edge: { [seen]: target },
      limit: 100,
    });
    expect(allowed.ok, JSON.stringify(allowed.error)).toBe(true);
    expect(allowed.data.data.map((i) => i.id)).toContain(source);

    // `edge[X]=<target>` lists the items that point at the target, so honouring it would disclose an edge that `GET /edges/{id}` refuses.
    const refusedKind = await narrowClient.listItems({
      edge: { [unseen]: target },
      limit: 100,
    });
    expect(
      refusedKind.status,
      `a filter naming an unreadable edge type was answered: ${JSON.stringify(refusedKind.data)}`,
    ).toBe(403);
    expect(refusedKind.error?.error.code).toBe("edge_type_not_permitted");

    const refusedFullForm = await narrowClient.listItems({
      filter: `edge[${unseen}] eq "${target}"`,
      limit: 100,
    });
    expect(
      refusedFullForm.status,
      `the full filter form was answered where the shorthand was refused: ${JSON.stringify(refusedFullForm.data)}`,
    ).toBe(403);
    expect(refusedFullForm.error?.error.code).toBe("edge_type_not_permitted");

    // A term inside a group is judged as one outside it.
    const grouped = await narrowClient.listItems({
      filter: `(edge[${unseen}] eq "${target}" OR tags in ["none"]) AND type eq "core.note"`,
      limit: 100,
    });
    expect(
      grouped.status,
      `a group holding an unreadable edge type was answered: ${JSON.stringify(grouped.data)}`,
    ).toBe(403);
    expect(grouped.error?.error.code).toBe("edge_type_not_permitted");
    const groupedSeen = await narrowClient.listItems({
      filter: `(edge[${seen}] eq "${target}" OR tags in ["none"]) AND type eq "core.note"`,
      limit: 100,
    });
    expect(groupedSeen.ok, JSON.stringify(groupedSeen.error)).toBe(true);
    expect(groupedSeen.data.data.map((i) => i.id)).toContain(source);

    const hiddenAnchor = await narrowClient.listItems({
      backref: { [seen]: hiddenSource },
      limit: 100,
    });
    const missingAnchor = await narrowClient.listItems({
      backref: { [seen]: generateId() },
      limit: 100,
    });
    expect(hiddenAnchor.status).toBe(200);
    expect(hiddenAnchor.data).toEqual(missingAnchor.data);
    expect(hiddenAnchor.data.data).toEqual([]);

    // And its witness: the same direction anchored on an item this
    // credential may read is answered.
    const allowedSource = await narrowClient.listItems({
      backref: { [seen]: source },
      limit: 100,
    });
    expect(allowedSource.ok, JSON.stringify(allowedSource.error)).toBe(true);
    expect(allowedSource.data.data.map((i) => i.id)).toContain(target);

    const searchWitness = await narrowClient.search("ep-filter-source", {
      filter: `edge[${seen}] eq "${target}"`,
    });
    expect(searchWitness.ok, JSON.stringify(searchWitness.error)).toBe(true);
    expect(
      searchWitness.data.data.map((r) => r.item.id),
      "search dropped an item matching a term the credential may read",
    ).toContain(source);

    const searchRefused = await narrowClient.search("ep-filter-source", {
      filter: `edge[${unseen}] eq "${target}"`,
    });
    expect(
      searchRefused.status,
      `search answered a filter naming an unreadable edge type: ${JSON.stringify(searchRefused.data)}`,
    ).toBe(403);
    expect(searchRefused.error?.error.code).toBe("edge_type_not_permitted");

    const writerKey = await makeKey("underitem-filter-bulk", {
      type_permissions: { "core.note": "write" },
      edge_permissions: { [seen]: "read" },
    });
    const bulk = (filter: string) =>
      new MarfaClient({ baseUrl: apiUrl, apiKey: writerKey.key }).rawRequest<{
        matched?: number;
      }>("/items/bulk-actions", {
        method: "POST",
        body: {
          filter: { filter },
          action: "update_tags",
          add: ["ep-filter-bulk"],
          dry_run: true,
        },
      });
    const bulkWitness = await bulk(`edge[${seen}] eq "${target}"`);
    expect(bulkWitness.status, JSON.stringify(bulkWitness.error)).toBe(200);
    const bulkRefused = await bulk(`edge[${unseen}] eq "${target}"`);
    expect(
      bulkRefused.status,
      `bulk-actions answered a filter naming an unreadable edge type: ${JSON.stringify(bulkRefused.data)}`,
    ).toBe(403);
    expect(bulkRefused.error?.error.code).toBe("edge_type_not_permitted");
  });

  it("refuses the term on GET /items/stats and on a view's items, and answers one the credential may read", async () => {
    const seen = await kind("stats-seen");
    const unseen = await kind("stats-unseen");
    const source = await scopedItem(client, "stats-source");
    const target = await scopedItem(client, "stats-target");
    await edge(source, target, seen);
    await edge(source, target, unseen);

    const narrow = await makeKey("underitem-stats-narrow", {
      type_permissions: { "core.note": "read", "system.view": "read" },
      edge_permissions: { [seen]: "read" },
    });
    const narrowClient = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: narrow.key,
    });
    const stats = (query: string) =>
      narrowClient.rawRequest<Record<string, number>>(`/items/stats?${query}`);

    for (const [seenQuery, unseenQuery] of [
      [`edge[${seen}]=${target}`, `edge[${unseen}]=${target}`],
      [`backref[${seen}]=${source}`, `backref[${unseen}]=${source}`],
      [
        `filter=${encodeURIComponent(`edge[${seen}] eq "${target}"`)}`,
        `filter=${encodeURIComponent(`edge[${unseen}] eq "${target}"`)}`,
      ],
    ] as const) {
      const witness = await stats(seenQuery);
      expect(witness.status, JSON.stringify(witness.error)).toBe(200);
      expect(witness.data).toEqual({ active: 1 });
      const refused = await stats(unseenQuery);
      expect(
        refused.status,
        `stats answered ${unseenQuery}: ${JSON.stringify(refused.data)}`,
      ).toBe(403);
      expect(refused.error?.error.code).toBe("edge_type_not_permitted");
    }

    const viewOf = async (filter: string): Promise<string> => {
      const made = await client.createView({
        title: `ep-${filter}`,
        query: { filter },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackView(ctx, made.data.item.id);
      return made.data.item.id;
    };
    const seenView = await viewOf(`edge[${seen}] eq "${target}"`);
    const unseenView = await viewOf(`edge[${unseen}] eq "${target}"`);

    const witness = await narrowClient.listViewItems(seenView, { limit: 100 });
    expect(witness.ok, JSON.stringify(witness.error)).toBe(true);
    expect(witness.data.data.map((item) => item.id)).toEqual([source]);
    const refused = await narrowClient.listViewItems(unseenView, {
      limit: 100,
    });
    expect(
      refused.status,
      `a view's items answered a term naming an unreadable edge type: ${JSON.stringify(refused.data)}`,
    ).toBe(403);
    expect(refused.error?.error.code).toBe("edge_type_not_permitted");
  });
});

describe("an edge write says nothing of a to item the credential cannot read", () => {
  let writer: MarfaClient;
  let source: string;
  let unreadable: string;
  let readable: string;
  const UPSERT_SOURCE_ID = "target-blind-upsert";

  beforeAll(async () => {
    const key = await makeKey("target-blind", {
      type_permissions: { "core.note": "write", "core.task": "read" },
      edge_permissions: { "*": "write" },
    });
    writer = new MarfaClient({ baseUrl: apiUrl, apiKey: key.key });
    source = await scopedItem(writer, "target-blind-source");

    const bookmark = await client.createItem(
      createBookmark({ source: ctx.source }),
    );
    expect(bookmark.ok).toBe(true);
    trackItem(ctx, bookmark.data.item.id);
    unreadable = bookmark.data.item.id;
    const task = await client.createItem(createTask({ source: ctx.source }));
    expect(task.ok).toBe(true);
    trackItem(ctx, task.data.item.id);
    readable = task.data.item.id;

    const keyed = await writer.createItem(
      createNote({
        source_id: UPSERT_SOURCE_ID,
        properties: { body: "upserted" },
      }),
    );
    expect(keyed.status).toBe(201);
    trackItem(ctx, keyed.data.item.id);
  });

  const doors: {
    name: string;
    write: (edgeType: string, target: string) => Promise<ApiResponse<unknown>>;
  }[] = [
    {
      name: "POST /edges",
      write: (edgeType, target) =>
        writer.createEdge({
          from_id: source,
          to_id: target,
          edge_type: edgeType,
        }),
    },
    {
      name: "POST /edges/bulk (atomic)",
      write: (edgeType, target) =>
        writer.bulkEdges({
          edges: [{ from_id: source, to_id: target, edge_type: edgeType }],
        }),
    },
    {
      name: "POST /edges/bulk (not atomic)",
      write: (edgeType, target) =>
        writer.bulkEdges({
          atomic: false,
          edges: [{ from_id: source, to_id: target, edge_type: edgeType }],
        }),
    },
    {
      name: "POST /items with edges",
      write: (edgeType, target) =>
        writer.createItem(
          createNote({
            properties: { body: "inline edge" },
            edges: { [edgeType]: [target] },
          }),
        ),
    },
    {
      name: "POST /items with edges, resolving a natural key",
      write: (edgeType, target) =>
        writer.createItem(
          createNote({
            source_id: UPSERT_SOURCE_ID,
            properties: { body: "upserted" },
            edges: { [edgeType]: [target] },
          }),
        ),
    },
    {
      name: "PATCH /items/{id} with edges",
      write: async (edgeType, target) => {
        const current = await writer.getItem(source);
        return writer.updateItem(source, {
          version: current.data.item.version,
          edges: { [edgeType]: [target] },
        });
      },
    },
    {
      name: "POST /items/bulk with edges",
      write: (edgeType, target) =>
        writer.bulkItems([
          {
            type: "core.note",
            properties: { body: "inline edge in bulk" },
            edges: { [edgeType]: [target] },
          },
        ]),
    },
  ];

  function track(r: ApiResponse<unknown>, door: string): void {
    const data = r.data as {
      item?: { id: string };
      edge?: { id: string };
      results?: { id?: string }[];
    };
    if (data.item) trackItem(ctx, data.item.id);
    if (data.edge) trackEdge(ctx, data.edge.id);
    for (const { id } of data.results ?? []) {
      if (id === undefined) continue;
      if (door.startsWith("POST /edges")) trackEdge(ctx, id);
      else trackItem(ctx, id);
    }
  }

  function answer(r: ApiResponse<unknown>, target: string): string {
    return JSON.stringify({ status: r.status, body: r.error ?? r.data })
      .split(target)
      .join("<target>");
  }

  it.each(doors)(
    "$name answers an unreadable to item as a missing one, whatever its type",
    async (door) => {
      // The witnesses: a readable target is written, and a readable target
      // of the wrong type meets the constraint, so both answers exist.
      const accepted = await door.write("about", readable);
      expect(accepted.status, answer(accepted, readable)).toBeLessThan(300);
      track(accepted, door.name);
      const wrongType = await door.write("in-collection", readable);
      expect(answer(wrongType, readable)).toContain(
        "edge_constraint_violation",
      );

      const missing = generateId();
      const expected = answer(await door.write("about", missing), missing);
      expect(expected).toContain("item_not_found");
      expect(answer(await door.write("in-collection", missing), missing)).toBe(
        expected,
      );
      expect(answer(await door.write("about", unreadable), unreadable)).toBe(
        expected,
      );
      expect(
        answer(await door.write("in-collection", unreadable), unreadable),
      ).toBe(expected);
    },
  );

  it("answers an unreadable to item as a missing one on the bulk door, where an edge to it already exists", async () => {
    const from = await scopedItem(writer, "target-blind-existing");
    for (const target of [readable, unreadable]) {
      const held = await client.createEdge({
        from_id: from,
        to_id: target,
        edge_type: "about",
      });
      expect(held.status).toBe(201);
      trackEdge(ctx, held.data.edge.id);
    }

    const missing = generateId();
    for (const mode of ["upsert", "create_only"] as const) {
      for (const atomic of [true, false]) {
        const write = (target: string) =>
          writer.bulkEdges({
            mode,
            atomic,
            edges: [{ from_id: from, to_id: target, edge_type: "about" }],
          });
        // The witness: the matched edge answers for a target the key reads.
        const matched = await write(readable);
        expect(matched.status).toBe(200);
        expect(JSON.stringify(matched.data)).toContain(
          mode === "upsert" ? '"updated"' : '"duplicate_edge"',
        );

        const expected = answer(await write(missing), missing);
        expect(expected).toContain("item_not_found");
        expect(answer(await write(unreadable), unreadable)).toBe(expected);
      }
    }
  });

  it("keeps an edge the item holds to an unreadable to item where a write lists it, and answers one the item does not hold as missing", async () => {
    const other = await client.createItem(
      createBookmark({ source: ctx.source }),
    );
    expect(other.ok, JSON.stringify(other.error)).toBe(true);
    trackItem(ctx, other.data.item.id);
    const unlinked = other.data.item.id;
    const missing = generateId();
    const key = `target-blind-kept-${generateId()}`;
    const made = await writer.createItem(
      createNote({ source_id: key, properties: { body: "kept" } }),
    );
    expect(made.status).toBe(201);
    const id = made.data.item.id;
    trackItem(ctx, id);
    const held = await client.createEdge({
      from_id: id,
      to_id: unreadable,
      edge_type: "about",
      properties: { note: "theirs" },
    });
    expect(held.status, JSON.stringify(held.error)).toBe(201);

    const keyed = (about: string[], body: string) =>
      createNote({ source_id: key, properties: { body }, edges: { about } });
    const kept = [
      {
        name: "POST /items",
        write: (about: string[], body: string) =>
          writer.createItem(keyed(about, body)),
      },
      {
        name: "PATCH /items/{id}",
        write: async (about: string[], body: string) =>
          writer.updateItem(id, {
            version: (await client.getItem(id)).data.item.version,
            properties: { body },
            edges: { about },
          }),
      },
      {
        name: "POST /items/bulk",
        write: (about: string[], body: string) =>
          writer.bulkItems([keyed(about, body)]),
      },
    ];
    for (const { name, write } of kept) {
      const landed = await write([unreadable, readable], `by ${name}`);
      expect(landed.status, `${name}: ${JSON.stringify(landed.error)}`).toBe(
        200,
      );
      expect((await client.getItem(id)).data.item.properties.body).toBe(
        `by ${name}`,
      );
      const edges = await client.listItemEdges(id, { edge_type: "about" });
      expect(
        edges.data.data.find((edge) => edge.to_id === unreadable),
        name,
      ).toMatchObject({
        id: held.data.edge.id,
        version: 1,
        properties: { note: "theirs" },
      });

      const refused = (target: string) =>
        write([unreadable, target], "refused");
      const expected = answer(await refused(missing), missing);
      expect(expected, name).toContain("item_not_found");
      expect(answer(await refused(unlinked), unlinked), name).toBe(expected);
    }

    const blind = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: (
        await makeKey("target-blind-edges", {
          type_permissions: { "core.note": "write" },
          edge_permissions: { references: "write" },
        })
      ).key,
    });
    const untold = async (target: string) =>
      answer(
        await blind.updateItem(id, {
          version: (await client.getItem(id)).data.item.version,
          edges: { about: [target] },
        }),
        target,
      );
    expect(await untold(unreadable)).toBe(await untold(missing));
  });

  it("answers an unreadable to item as a missing one on a stale PATCH, before the version is read", async () => {
    const from = await scopedItem(writer, "target-blind-stale");
    const bumped = await writer.updateItem(from, {
      version: 1,
      properties: { body: "moved on" },
    });
    expect(bumped.status).toBe(200);
    const stale = (target: string) =>
      writer.updateItem(from, { version: 1, edges: { about: [target] } });

    // The witness: a readable target reaches the version check and is refused.
    const conflict = await stale(readable);
    expect(conflict.status).toBe(409);
    expect(conflict.error?.error.code).toBe("version_conflict");

    const missing = generateId();
    const expected = answer(await stale(missing), missing);
    expect(expected).toContain("item_not_found");
    expect(answer(await stale(unreadable), unreadable)).toBe(expected);
  });
});
