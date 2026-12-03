import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  cleanup,
} from "../../utils/setup.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";

// A publish moved back inside the write transaction is rolled back with everything else, so the stored log reads correctly and only a live subscriber sees the phantom `item.updated`.
// The failure has to be one the transaction is already inside: a patch naming a missing edge target is refused during validation, before any transaction opens, and would pass against a server that publishes from inside it. A cycle lands in the right place: its check runs after the item is written, and `edge_cycle` is asserted because no earlier refusal carries that code.

// Searched for anywhere in any frame rather than by event shape: a publish inside the transaction could announce the doomed write under more than one event name.
const PHANTOM_BODY = "post-commit-phantom-must-not-be-announced";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "sync",
    "post-commit",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

describe("post-commit emission", () => {
  it("a write that rolls back announces nothing, while one that commits does", async (context) => {
    const [parent, child] = await Promise.all([
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "post-commit-parent" },
      }),
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "post-commit-child" },
      }),
    ]);
    expect(parent.ok && child.ok).toBe(true);
    const parentId = parent.data.item.id;
    const id = child.data.item.id;
    trackItem(ctx, parentId);
    trackItem(ctx, id);

    const hierarchy = await client.createEdge({
      from_id: parentId,
      to_id: id,
      edge_type: "parent-of",
    });
    expect(
      hierarchy.ok,
      `could not build the hierarchy the cycle needs: ${JSON.stringify(hierarchy.error)}`,
    ).toBe(true);
    trackEdge(ctx, hierarchy.data.edge.id);

    const outcome = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        // The control leg. A write that commits must reach the subscriber,
        // otherwise "the rolled-back write announced nothing" is a statement
        // about a dead stream rather than about the server's ordering.
        const committed = await client.updateItem(id, {
          properties: { body: "post-commit-committed" },
          version: child.data.item.version,
        });
        expect(committed.ok).toBe(true);
        const committedVersion = committed.data.item.version;

        const seen = await collectUntil(
          stream,
          (events) =>
            events.some(
              (e) =>
                e.event === "item.updated" &&
                (e.data as { item?: { id?: string } })?.item?.id === id,
            ),
          `item.updated for the committed write on ${id}`,
          context.signal,
        );

        // The ordering control: the same request at a version already passed is refused by the item write at the top of the transaction, so a 409 shows the item is written before the cycle refuses it; were it the other way round, the rolled-back leg would roll back nothing.
        const ordering = await client.updateItem(id, {
          properties: { body: PHANTOM_BODY },
          version: committedVersion - 1,
          edges: { "parent-of": [parentId] },
        });
        expect(
          ordering.status,
          "a stale version lost to the edge check, so the item is not written before the refusal and this test is not measuring a rollback",
        ).toBe(409);

        const rolledBack = await client.updateItem(id, {
          properties: { body: PHANTOM_BODY },
          // The current version, so this write reaches the in-transaction edge
          // check that is the point of the leg. The stale leg above is the
          // ordering control and is deliberately the only one that conflicts.
          version: committedVersion,
          edges: { "parent-of": [parentId] },
        });

        // Written after the refusal, so the phantom's absence is a finding rather than a quiet moment: item events arrive in publish order, and a fixed window could let a busy target hide the frame under test.
        const sentinel = await client.createItem({
          type: "core.note",
          source: ctx.source,
          properties: { body: `post-commit-sentinel-${ctx.runId}` },
        });
        expect(sentinel.ok).toBe(true);
        trackItem(ctx, sentinel.data.item.id);

        const rest = await collectUntil(
          stream,
          (events) =>
            events.some(
              (e) =>
                (e.data as { item?: { id?: string } })?.item?.id ===
                sentinel.data.item.id,
            ),
          `item.created for the sentinel written after the refusal (${sentinel.data.item.id})`,
          context.signal,
        );
        return {
          committedVersion,
          rolledBackStatus: rolledBack.status,
          rolledBackCode: rolledBack.error?.error.code,
          events: [...seen.events, ...rest.events],
        };
      },
    );

    expect(outcome.rolledBackStatus).toBe(400);
    expect(
      outcome.rolledBackCode,
      "the patch was refused somewhere other than the in-transaction edge check, so no item was written and there was never a phantom to announce",
    ).toBe("edge_cycle");

    // Nothing the subscriber received carries the rolled-back body. This is
    // the discriminator: it is the only assertion here that fails when the
    // publish moves back inside the transaction.
    const phantomEvents = outcome.events.filter((e) =>
      JSON.stringify(e.data).includes(PHANTOM_BODY),
    );
    expect(
      phantomEvents.map((e) => e.event),
      "a rolled-back write was announced to a live subscriber",
    ).toEqual([]);

    const after = await client.getItem(id);
    expect(after.ok).toBe(true);
    expect(after.data.item.properties.body).toBe("post-commit-committed");
    expect(after.data.item.version).toBe(outcome.committedVersion);
  });

  it("a write that rolls back leaves no event in the log, so a replay from before it carries none", async (context) => {
    const [parent, child] = await Promise.all([
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "post-commit-log-parent" },
      }),
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "post-commit-log-child" },
      }),
    ]);
    expect(parent.ok && child.ok).toBe(true);
    trackItem(ctx, parent.data.item.id);
    trackItem(ctx, child.data.item.id);
    const hierarchy = await client.createEdge({
      from_id: parent.data.item.id,
      to_id: child.data.item.id,
      edge_type: "parent-of",
    });
    expect(hierarchy.ok).toBe(true);
    trackEdge(ctx, hierarchy.data.edge.id);

    const head = await baselineEventId(apiUrl, apiKey, context.signal);

    const committed = await client.updateItem(child.data.item.id, {
      properties: { body: "post-commit-log-committed" },
      version: child.data.item.version,
    });
    expect(committed.ok).toBe(true);
    const rolledBack = await client.updateItem(child.data.item.id, {
      properties: { body: PHANTOM_BODY },
      version: committed.data.item.version,
      edges: { "parent-of": [parent.data.item.id] },
    });
    expect(rolledBack.error?.error.code).toBe("edge_cycle");
    const sentinel = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: `post-commit-log-sentinel-${ctx.runId}` },
    });
    expect(sentinel.ok).toBe(true);
    trackItem(ctx, sentinel.data.item.id);

    const { events } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: head },
      (stream) =>
        collectUntil(
          stream,
          (evts) =>
            evts.some(
              (e) =>
                (e.data as { item?: { id?: string } })?.item?.id ===
                sentinel.data.item.id,
            ),
          "the replay to reach the sentinel written after the refusal",
          context.signal,
        ),
    );
    // The witness: the committed write is in the log, so the replay covers
    // the window the refused one fell in.
    expect(
      events.some(
        (e) =>
          e.event === "item.updated" &&
          (e.data as { item?: { id?: string } })?.item?.id ===
            child.data.item.id,
      ),
    ).toBe(true);
    expect(
      events
        .filter((e) => JSON.stringify(e.data).includes(PHANTOM_BODY))
        .map((e) => e.event),
      "a rolled-back write is in the log, where a replay carries it",
    ).toEqual([]);
  });
});
