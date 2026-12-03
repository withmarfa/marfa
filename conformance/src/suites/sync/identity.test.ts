import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  cleanup,
} from "../../utils/setup.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";

// The event is the assertion, not the create response: a server could echo the requested id and store its own, and the client would then hold the item twice, a duplicate no refresh clears.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "sync",
    "identity",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

describe("client-minted ids", () => {
  it("keeps the id a client mints for an item, on the item and on the event", async (context) => {
    const id = uuidv7();
    // Carries this run's id, because the stream carries every write on the server: a fixed literal lets concurrent runs pick up each other's frames.
    const marker = `identity-item-${ctx.runId}`;

    const events = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        const created = await client.createItem({
          id,
          type: "core.note",
          source: ctx.source,
          properties: { body: marker },
        });
        expect(
          created.ok,
          `a client-minted id was refused: ${JSON.stringify(created.error)}`,
        ).toBe(true);
        trackItem(ctx, created.data.item.id);
        expect(created.data.item.id).toBe(id);

        const seen = await collectUntil(
          stream,
          (evts) =>
            evts.some(
              (e) =>
                e.event === "item.created" &&
                (e.data as { item?: { properties?: { body?: string } } })?.item
                  ?.properties?.body === marker,
            ),
          `item.created for the client-minted item ${id}`,
          context.signal,
        );
        return seen.events;
      },
    );

    // Matched on the body rather than the id: matching on the id would never find the event of a server that stored its own id, and report a timeout.
    const announced = events.find(
      (e) =>
        (e.data as { item?: { properties?: { body?: string } } })?.item
          ?.properties?.body === marker,
    );
    expect(announced).toBeDefined();
    expect(
      (announced!.data as { item: { id: string } }).item.id,
      "the event announced a different id from the one the client minted, so the client now holds the item twice",
    ).toBe(id);

    const fetched = await client.getItem(id);
    expect(fetched.ok).toBe(true);
    expect(fetched.data.item.id).toBe(id);
  });

  it("keeps the id a client mints for an edge", async (context) => {
    const [source, target] = await Promise.all([
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "identity-edge-source" },
      }),
      client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "identity-edge-target" },
      }),
    ]);
    expect(source.ok && target.ok).toBe(true);
    trackItem(ctx, source.data.item.id);
    trackItem(ctx, target.data.item.id);

    const id = uuidv7();
    const events = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        const created = await client.createEdge({
          id,
          from_id: source.data.item.id,
          to_id: target.data.item.id,
          edge_type: "about",
        });
        expect(
          created.ok,
          `a client-minted edge id was refused: ${JSON.stringify(created.error)}`,
        ).toBe(true);
        trackEdge(ctx, created.data.edge.id);
        expect(created.data.edge.id).toBe(id);

        const seen = await collectUntil(
          stream,
          (evts) =>
            evts.some(
              (e) =>
                e.event === "edge.created" &&
                (e.data as { edge?: { from_id?: string } })?.edge?.from_id ===
                  source.data.item.id,
            ),
          `edge.created for the client-minted edge ${id}`,
          context.signal,
        );
        return seen.events;
      },
    );

    const announced = events.find(
      (e) =>
        (e.data as { edge?: { from_id?: string } })?.edge?.from_id ===
        source.data.item.id,
    );
    expect(announced).toBeDefined();
    expect(
      (announced!.data as { edge: { id: string } }).edge.id,
      "the event announced a different edge id from the one the client minted, so a replayed create duplicates the edge on the device that made it",
    ).toBe(id);
  });
});
