import { describe, expect, it } from "vitest";
import {
  ExactNumber,
  fingerprintOf,
  itemFingerprint,
  parseExact,
  type Exact,
} from "./fingerprint.js";

const FIRST = {
  type: "core.note",
  tier: "library",
  occurred_at: "2026-01-02T03:04:05.006Z",
  source_id: null,
};

// The table of `versions/fingerprint-vectors`, each content as the JSON the server stores.
const VECTORS: [string, "item" | "edge" | "row", string, string, string?][] = [
  [
    "the first row",
    "item",
    `{"title":"Hello","body":""}`,
    "1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124",
  ],
  [
    "members in another order",
    "item",
    `{"body":"","title":"Hello"}`,
    "1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124",
  ],
  [
    "a member holding null",
    "item",
    `{"title":"Hello","body":"","due":null}`,
    "1:899aa9be176f1efb6f499a0bb4bb65e66caaec24efcbbc8b28ca70cb0ece1057",
  ],
  [
    "a whole number",
    "item",
    `{"count":1}`,
    "1:57a159015f6593250733c867fd042b0c3dc8d3cec26a94041556e7c116e2b94c",
  ],
  [
    "an integer past 2^53",
    "item",
    `{"count":9007199254740993}`,
    "1:42b002934b6df48b5467ce4fd44b5aae168411fb64a088f1af6b1e68f1319eef",
  ],
  [
    "2^53",
    "item",
    `{"count":9007199254740992}`,
    "1:800c9283617289d29b8d4ba31f5302203333e32fa768e461de4564e7823a3e16",
  ],
  [
    "a composed accent",
    "item",
    `{"title":"Café","tags":["b","a"]}`,
    "1:ae6e6597c3f540c3777634176bd1a6f2accd2cd3e87897d90afd33dfc35e38f5",
    "ext-1",
  ],
  [
    "a combining accent",
    "item",
    `{"title":"Café","tags":["b","a"]}`,
    "1:f745c958d90ff16f427c0b92036af999503ae03ba2943df8987a1fae64465d0d",
    "ext-1",
  ],
  [
    "an edge",
    "edge",
    `{"edge_type":"parent-of","from_id":"0190a5b0-0000-7000-8000-000000000001","to_id":"0190a5b0-0000-7000-8000-000000000002","properties":{}}`,
    "1:b0fb33a9b05c20b738473318f5ea20040feef5a4dfcbcb36f20f96786d0d97a9",
  ],
  [
    "a row",
    "row",
    `{"name":"Ada","score":1e+21,"ok":true}`,
    "1:576129bc5d8db19c1c3ab8a712e5588b056930f485324f05ca1093aabff9ed42",
  ],
  [
    "negative numbers",
    "item",
    `{"count":-42,"ratio":-0.5}`,
    "1:f97c12834d7345020a72f1b6b0e4a218469e91d86c91f83bc579a0383b24e128",
  ],
  [
    "nested values",
    "item",
    `{"meta":{"list":[[1,"x"],{"k":null}],"flag":false}}`,
    "1:7e6b13e996bf57d05568d56de097c3912025f1408d4f85da1b8cb14a4496a731",
  ],
  [
    "empty values",
    "item",
    `{"list":[],"map":{},"text":""}`,
    "1:58d5aa769baf7bb09cbca2eedc2a5301c87931586933bf1a583ac9fa1a8796dd",
  ],
  [
    "a four-byte character",
    "item",
    `{"title":"\u{1F600} note"}`,
    "1:488753d6dd3d955224f29c15076c0c48fb8e0d1aefb47d5b00b9df4da8699044",
  ],
];

describe("the fingerprint a fixture computes", () => {
  it.each(VECTORS)(
    "gives the contract's fingerprint for %s",
    (_label, kind, content, expected, sourceId) => {
      const parsed = parseExact<{ [key: string]: Exact }>(content);
      const found =
        kind === "item"
          ? itemFingerprint({
              ...FIRST,
              source_id: sourceId ?? null,
              properties: parsed,
            })
          : fingerprintOf(kind, parsed);
      expect(found).toBe(expected);
    },
  );

  it("encodes every spelling of one stored number alike, and keeps the digits of an integer past 2^53", () => {
    const one = itemFingerprint({ ...FIRST, properties: { count: 1 } });
    for (const spelling of ["1", "1.0", "1e0", "10E-1"]) {
      expect(
        itemFingerprint({
          ...FIRST,
          properties: { count: new ExactNumber(spelling) },
        }),
        spelling,
      ).toBe(one);
    }
    const kept = itemFingerprint({
      ...FIRST,
      properties: parseExact(`{"count":9007199254740993}`),
    });
    const rounded = itemFingerprint({
      ...FIRST,
      properties: parseExact(`{"count":9007199254740993.0}`),
    });
    expect(kept).not.toBe(rounded);
    expect(rounded).toBe(
      itemFingerprint({ ...FIRST, properties: { count: 9007199254740992 } }),
    );
  });

  it("fingerprints content as JSON carries it, a key set to undefined absent and an element null", () => {
    const sent = { query: { types: ["core.note"] }, defaults: undefined };
    expect(itemFingerprint({ ...FIRST, properties: sent })).toBe(
      itemFingerprint({
        ...FIRST,
        properties: parseExact(JSON.stringify(sent)),
      }),
    );
    expect(
      fingerprintOf("row", { list: [undefined] as unknown as Exact }),
    ).toBe(
      fingerprintOf("row", parseExact(JSON.stringify({ list: [undefined] }))),
    );
  });
});
