import { describe, it, expect, beforeAll, afterAll } from "vitest";
import type { TestContext } from "../../client/types.js";
import { MarfaClient } from "../../client/api.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("compliance", "publisher-types"));
});

afterAll(async () => {
  await cleanup(ctx);
});

describe("publisher types", () => {
  it("accepts a two-segment publisher type identifier", async () => {
    const r = await client.createItem({
      type: "acme.deal",
      properties: {},
    });
    // Named gate: the two create-time gates run in order, grammar then registration, so stopping at the registration gate proves the grammar accepted the identifier.
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("unknown_type");
  });

  it("reserved-root prefix-match heuristic does not false-positive", async () => {
    // `core-pub` and the rest are not reserved roots: each clears the grammar gate and stops at the registration one, so a prefix-match heuristic would reject earlier and only naming the gate catches it.
    for (const reserved of ["core", "system", "app", "user", "marfa"]) {
      const r = await client.createItem({
        type: `${reserved}-pub.deal`,
        properties: {},
      });
      expect(r.status).toBe(400);
      expect(r.error?.error.code).toBe("unknown_type");
    }
  });

  it("registers a publisher type whose root only looks reserved", async () => {
    for (const reserved of ["core", "system", "app", "user", "marfa"]) {
      const id = `${reserved}-pub.thing-${ctx.runId}`;
      const registered = await client.registerType({
        id,
        fields: { name: { type: "string", required: true } },
      });
      expect(registered.status, id).toBe(201);
      expect(registered.data.id).toBe(id);

      const item = await client.createItem({
        type: id,
        properties: { name: "kept" },
        source: ctx.source,
      });
      expect(item.status, id).toBe(201);
      trackItem(ctx, item.data.item.id);
      const refused = await client.createItem({
        type: id,
        properties: {},
        source: ctx.source,
      });
      expect(refused.status, id).toBe(400);
      expect(refused.error?.error.code, id).toBe("invalid_properties");
    }
  });
});
