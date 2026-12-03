import { existsSync, readdirSync, type Dirent } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";

const PACKAGES_DIR = "packages";

function testedPackages(): string[] {
  return readdirSync(PACKAGES_DIR, { withFileTypes: true })
    .filter((e) => e.isDirectory())
    .map((e) => e.name)
    .filter((name) => hasTests(join(PACKAGES_DIR, name, "src")))
    .sort();
}

function hasTests(dir: string): boolean {
  let entries: Dirent[];
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return false;
  }
  for (const entry of entries) {
    if (entry.isDirectory()) {
      if (hasTests(join(dir, entry.name))) return true;
    } else if (entry.name.endsWith(".test.ts")) {
      return true;
    }
  }
  return false;
}

async function resolvedTestOptions(
  pkg: string,
): Promise<Record<string, unknown>> {
  const path = resolve(PACKAGES_DIR, pkg, "vitest.config.ts");
  if (!existsSync(path)) return {};
  const module = (await import(
    /* @vite-ignore */ pathToFileURL(path).href
  )) as {
    default?: { test?: Record<string, unknown> };
  };
  return module.default?.test ?? {};
}

describe("every package runs its tests on a chosen budget", () => {
  it("finds the packages it is meant to be checking", () => {
    const packages = testedPackages();
    expect(packages.length).toBeGreaterThanOrEqual(1);
    expect(packages).toContain("client");
  });

  it("gives every tested package a vitest config of its own", () => {
    for (const pkg of testedPackages()) {
      expect(
        existsSync(join(PACKAGES_DIR, pkg, "vitest.config.ts")),
        `packages/${pkg} has tests but no vitest.config.ts, so it runs on Vitest's stock budget — the root config cannot reach it`,
      ).toBe(true);
    }
  });

  it("sets an explicit test and hook budget in each of them", async () => {
    for (const pkg of testedPackages()) {
      const options = await resolvedTestOptions(pkg);
      for (const key of ["testTimeout", "hookTimeout"] as const) {
        expect(
          typeof options[key],
          `packages/${pkg} does not resolve a ${key}, so it runs on Vitest's stock budget — spread sharedTestBudget from vitest.shared.ts, or choose a number here and say why`,
        ).toBe("number");
      }
    }
  });
});

describe("the ci-config project runs on a chosen budget", () => {
  it("sets an explicit test and hook budget in its inline block", async () => {
    const root = (await import(
      /* @vite-ignore */ pathToFileURL(resolve("vitest.config.ts")).href
    )) as {
      default: {
        test?: { projects?: (string | { test?: Record<string, unknown> })[] };
      };
    };
    const project = (root.default.test?.projects ?? []).find(
      (entry) => typeof entry === "object" && entry.test?.name === "ci-config",
    );
    expect(project, "the inline ci-config project").toBeDefined();
    const options = typeof project === "object" ? (project.test ?? {}) : {};
    for (const key of ["testTimeout", "hookTimeout"] as const) {
      expect(typeof options[key], `ci-config does not set ${key}`).toBe(
        "number",
      );
    }
  });
});
