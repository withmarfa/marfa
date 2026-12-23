import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";
import { createHighlight } from "../../generators/items.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext("compliance", "highlight"));
});

afterAll(async () => {
  await cleanup(ctx);
});

describe("core.highlight property-level", () => {
  it("shows its passage as its body and has no title field", async () => {
    const r = await client.getType("core.highlight");
    expect(r.ok).toBe(true);
    expect(r.data.display_hints).toEqual({
      body_field: "text",
      name_from_body: false,
      icon: "lucide:highlighter",
    });
  });

  it("creates with only the required text property", async () => {
    const r = await client.createItem({
      type: "core.highlight",
      properties: { text: "Only the required text." },
    });
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
    expect(r.data.item.properties.text).toBe("Only the required text.");
  });

  it("roundtrips all optional properties", async () => {
    const r = await client.createItem(createHighlight());
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
    const props = r.data.item.properties;
    expect(props.text).toBe("A memorable passage about distributed systems.");
    expect(props.color).toBe("yellow");
    expect(props.locator_type).toBe("offset");
    expect(props.start_location).toBe("100");
    expect(props.end_location).toBe("200");
    expect(props.exact).toBe("memorable passage");
    expect(props.prefix).toBe("A ");
    expect(props.suffix).toBe(" about distributed systems.");
  });

  it("lists exact, prefix, suffix, start_location and end_location as optional strings that search leaves out", async () => {
    const r = await client.getType("core.highlight");
    expect(r.ok).toBe(true);
    for (const name of [
      "exact",
      "prefix",
      "suffix",
      "start_location",
      "end_location",
    ]) {
      const field = r.data.fields[name];
      expect(field, name).toMatchObject({ type: "string", searchable: false });
      expect(field.required, name).not.toBe(true);
    }
    expect(r.data.fields.text.required).toBe(true);
    expect(r.data.fields.text.searchable).not.toBe(false);
  });

  it("keeps a quote anchor byte for byte, with spaces and line breaks at its ends", async () => {
    const anchor = {
      exact: "  the passage,\n\twith a tab  \n",
      prefix: `${"words before the passage ".repeat(40)}\r\n `,
      suffix: " \n\nand after it. ",
    };
    const created = await client.createItem({
      type: "core.highlight",
      source: ctx.source,
      properties: { text: "the passage, with a tab", ...anchor },
    });
    expect(created.ok).toBe(true);
    trackItem(ctx, created.data.item.id);
    const fetched = await client.getItem(created.data.item.id);
    expect(fetched.ok).toBe(true);
    const props = fetched.data.item.properties;
    expect(props.exact).toBe(anchor.exact);
    expect(props.prefix).toBe(anchor.prefix);
    expect(props.suffix).toBe(anchor.suffix);
  });

  it("is not found by a word only its prefix or suffix holds, though another highlight is found by the same word in its text", async () => {
    const before = `quotebefore${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const after = `quoteafter${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const anchored = await client.createItem({
      type: "core.highlight",
      source: ctx.source,
      properties: {
        text: "the passage itself",
        exact: "the passage itself",
        prefix: `${before} leads into `,
        suffix: ` and ${after} follows`,
      },
    });
    expect(anchored.ok).toBe(true);
    trackItem(ctx, anchored.data.item.id);
    // The witness: the same words are found where a highlight's text holds them.
    const witness = await client.createItem({
      type: "core.highlight",
      source: ctx.source,
      properties: { text: `${before} and ${after} in the passage` },
    });
    expect(witness.ok).toBe(true);
    trackItem(ctx, witness.data.item.id);

    for (const word of [before, after]) {
      const r = await client.search(word, { limit: 50 });
      expect(r.ok).toBe(true);
      const ids = r.data.data.map((hit) => hit.item.id);
      expect(ids, word).toContain(witness.data.item.id);
      expect(ids, word).not.toContain(anchored.data.item.id);
    }
  });

  it("is not found by its start_location, though it is found by a word in its text and another highlight by the same number in its text", async () => {
    const word = `offsetword${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const offset = String(
      100_000_000 + Math.floor(Math.random() * 900_000_000),
    );
    const positioned = await client.createItem({
      type: "core.highlight",
      source: ctx.source,
      properties: {
        text: `the ${word} passage`,
        locator_type: "offset",
        start_location: offset,
        end_location: String(Number(offset) + 20),
      },
    });
    expect(positioned.ok).toBe(true);
    trackItem(ctx, positioned.data.item.id);
    // The witness: the same number is found where a highlight's text holds it.
    const witness = await client.createItem({
      type: "core.highlight",
      source: ctx.source,
      properties: { text: `page ${offset} of the book` },
    });
    expect(witness.ok).toBe(true);
    trackItem(ctx, witness.data.item.id);

    const byWord = await client.search(word, { limit: 50 });
    expect(byWord.ok).toBe(true);
    expect(byWord.data.data.map((hit) => hit.item.id)).toContain(
      positioned.data.item.id,
    );

    const byOffset = await client.search(offset, { limit: 50 });
    expect(byOffset.ok).toBe(true);
    const ids = byOffset.data.data.map((hit) => hit.item.id);
    expect(ids).toContain(witness.data.item.id);
    expect(ids).not.toContain(positioned.data.item.id);
  });

  it("accepts an optional note alongside text", async () => {
    const r = await client.createItem({
      type: "core.highlight",
      properties: {
        text: "The passage itself.",
        note: "Why this matters to me.",
      },
    });
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
    expect(r.data.item.properties.note).toBe("Why this matters to me.");
  });

  it("rejects a highlight missing the required text property", async () => {
    const r = await client.createItem({
      type: "core.highlight",
      properties: { color: "yellow" },
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("invalid_properties");
    const errors = r.error?.error.details?.errors as
      Array<{ path: string }> | undefined;
    expect(errors?.map((e) => e.path)).toContain("/properties/text");
  });

  it("accepts each locator_type variant", async () => {
    const variants = [
      "offset",
      "page",
      "time",
      "cfi",
      "order",
      "none",
    ] as const;
    for (const locator_type of variants) {
      const r = await client.createItem({
        type: "core.highlight",
        properties: {
          text: `locator variant ${locator_type}`,
          locator_type,
          start_location: "0",
          end_location: "10",
        },
      });
      expect(r.ok).toBe(true);
      trackItem(ctx, r.data.item.id);
      expect(r.data.item.properties.locator_type).toBe(locator_type);
    }
  });

  it("the moment the highlight was made is the system occurred_at", async () => {
    const ts = "2026-03-15T10:00:00.000Z";
    const r = await client.createItem({
      type: "core.highlight",
      properties: { text: "Timestamp check." },
      occurred_at: ts,
    });
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
    expect(r.data.item.occurred_at).toBe(ts);
  });

  it("has no highlighted_at property on item or properties", async () => {
    const r = await client.createItem(createHighlight());
    expect(r.ok).toBe(true);
    trackItem(ctx, r.data.item.id);
    const props = r.data.item.properties as Record<string, unknown>;
    expect(props.highlighted_at).toBeUndefined();
    expect(
      (r.data.item as unknown as Record<string, unknown>).highlighted_at,
    ).toBeUndefined();
  });
});
