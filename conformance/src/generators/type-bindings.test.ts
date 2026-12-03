import { readFileSync } from "node:fs";
import { describe, it, expect } from "vitest";
import * as itemGenerators from "./items.js";
import { PROFILES } from "../suites/load/profiles.js";

const ALL_TYPE_IDS: string[] = (
  JSON.parse(
    readFileSync(
      new URL(
        "../../../core/marfa-rules/src/builtin_catalog.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ) as { types: { id: string }[] }
).types.map(({ id }) => id);

const REGISTERED = new Set<string>(ALL_TYPE_IDS);

const PLATFORM_ROOTS = new Set<string>(
  ALL_TYPE_IDS.map((id) => id.split(".")[0]!),
);

function isPlatformType(typeId: string): boolean {
  return PLATFORM_ROOTS.has(typeId.split(".")[0]!);
}

function emittedTypes(): Array<{ generator: string; type: string }> {
  const emitted: Array<{ generator: string; type: string }> = [];

  for (const [name, exported] of Object.entries(itemGenerators)) {
    if (typeof exported !== "function") continue;

    let produced: unknown;
    try {
      produced = (exported as (o?: object) => unknown)({});
    } catch {
      continue;
    }

    if (
      typeof produced !== "object" ||
      produced === null ||
      typeof (produced as { type?: unknown }).type !== "string"
    ) {
      continue;
    }

    emitted.push({
      generator: name,
      type: (produced as { type: string }).type,
    });
  }

  return emitted;
}

describe("generator type bindings", () => {
  it("discovers the item generators", () => {
    expect(emittedTypes().length).toBeGreaterThan(15);
  });

  it("every generated type is registered in the platform registry", () => {
    const unregistered = emittedTypes().filter(
      ({ type }) => !REGISTERED.has(type),
    );

    expect(
      unregistered,
      `generators emit type identifiers absent from the pinned registry: ${unregistered
        .map(({ generator, type }) => `${generator} -> ${type}`)
        .join(", ")}`,
    ).toEqual([]);
  });

  it("every generated type sits in a platform namespace", () => {
    const foreign = emittedTypes().filter(({ type }) => !isPlatformType(type));

    expect(foreign).toEqual([]);
  });

  it("load profiles distribute over registered types", () => {
    const seen: string[] = [];
    const unregistered: string[] = [];

    for (const profile of Object.values(PROFILES)) {
      for (const typeId of Object.keys(profile.typeDistribution)) {
        seen.push(typeId);
        if (!REGISTERED.has(typeId)) {
          unregistered.push(`${profile.name} -> ${typeId}`);
        }
      }
    }

    expect(seen.length).toBeGreaterThan(10);
    expect(unregistered).toEqual([]);
  });
});
