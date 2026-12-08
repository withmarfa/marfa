import { describe, expect, it } from "vitest";

import { document } from "./document.js";

// Swift's generator (swift-openapi-generator) skips a property a union case
// requires without defining, so each case defines what it requires.
function undefinedRequirements(node: unknown, path: string[] = []): string[] {
  if (Array.isArray(node)) {
    return node.flatMap((child, i) =>
      undefinedRequirements(child, [...path, String(i)]),
    );
  }
  if (node === null || typeof node !== "object") return [];
  const record = node as Record<string, unknown>;
  const found: string[] = [];
  for (const keyword of ["oneOf", "anyOf"]) {
    const cases = record[keyword];
    if (!Array.isArray(cases)) continue;
    cases.forEach((branch, i) => {
      if (branch === null || typeof branch !== "object") return;
      const { required, properties } = branch as Record<string, unknown>;
      if (!Array.isArray(required)) return;
      const defined =
        properties !== null && typeof properties === "object"
          ? Object.keys(properties)
          : [];
      for (const name of required as string[]) {
        if (!defined.includes(name)) {
          found.push(
            `${[...path, keyword, String(i)].join("/")} requires ${name}`,
          );
        }
      }
    });
  }
  for (const [key, child] of Object.entries(record)) {
    found.push(...undefinedRequirements(child, [...path, key]));
  }
  return found;
}

describe("the unions in the API description", () => {
  it("define in each case every property the case requires", () => {
    expect(undefinedRequirements(document)).toEqual([]);
  });

  it("names a case that requires a property only its parent defines", () => {
    const parent = {
      type: "object",
      properties: { a: { type: "string" } },
      oneOf: [{ required: ["a"] }],
    };
    expect(undefinedRequirements(parent, ["X"])).toEqual([
      "X/oneOf/0 requires a",
    ]);
  });
});
