import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { contractVersionOf } from "../packages/client/scripts/contract-version.js";
import { keyedWrites } from "../scripts/keyed-writes.js";

describe("the contract the core is built for", () => {
  it("is the one the document states", () => {
    const document = JSON.parse(
      readFileSync(new URL("../openapi.json", import.meta.url), "utf8"),
    ) as { info: { version: string } };
    const source = readFileSync(
      new URL("../core/marfa-rules/src/contract.rs", import.meta.url),
      "utf8",
    );
    const stated = /^pub const CONTRACT_VERSION: u64 = (\d+);$/m.exec(source);
    expect(stated, "contract.rs states no CONTRACT_VERSION").not.toBeNull();
    expect(Number(stated?.[1])).toBe(contractVersionOf(document.info.version));
  });

  it("lists the writes the document says take a key", () => {
    const document = JSON.parse(
      readFileSync(new URL("../openapi.json", import.meta.url), "utf8"),
    ) as Parameters<typeof keyedWrites>[0];
    const source = readFileSync(
      new URL("../core/marfa-rules/src/contract.rs", import.meta.url),
      "utf8",
    );
    const listed = [
      ...source.matchAll(/^ {4}\("([A-Z]+)", "([^"]+)"\),$/gm),
    ].map((match) => [match[1], match[2]]);
    expect(keyedWrites(document).length).toBeGreaterThan(0);
    expect(listed).toEqual(keyedWrites(document));
  });
});
