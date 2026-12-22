import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext, TypeSchema } from "../../client/types.js";
import { createTestContext, cleanup } from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("compliance", "refusal-entries"));
});

afterAll(async () => {
  await cleanup(ctx);
});

type Entry = Record<string, unknown>;

function entriesOf(error: { error: { details?: unknown } } | undefined) {
  const details = error?.error.details as { errors?: Entry[] } | undefined;
  expect(details?.errors, JSON.stringify(error)).toBeInstanceOf(Array);
  return details?.errors ?? [];
}

function expectNamedByPath(entries: Entry[], path: string) {
  const entry = entries.find((found) => found["path"] === path);
  expect(entry, JSON.stringify(entries)).toBeDefined();
  expect(typeof entry?.["message"]).toBe("string");
  for (const each of entries) {
    expect(each, JSON.stringify(each)).not.toHaveProperty("field");
  }
}

describe("every entry of details.errors names its fault in path", () => {
  it("names a refused property in path, with its message, on an invalid_properties refusal", async () => {
    const refused = await client.createItem({
      type: "core.entity",
      source: ctx.source,
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expectNamedByPath(entriesOf(refused.error), "name");
  });

  it("names a refused type in path, with its message, on a validation_error refusal", async () => {
    const refused = await client.createItem({
      type: "Not A Type",
      source: ctx.source,
      properties: { body: "x" },
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expectNamedByPath(entriesOf(refused.error), "type");
  });

  it("names a refused schema member in path, with its message, on an invalid_schema refusal", async () => {
    const refused = await client.registerType({
      fields: { name: { type: "string" as const } },
    } as unknown as TypeSchema);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_schema");
    expectNamedByPath(entriesOf(refused.error), "id");
  });
});
