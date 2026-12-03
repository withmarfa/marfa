import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";
import { dirname, join, relative, resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export const PLACEHOLDER = "0.0.0";

export interface Manifest {
  path: string;
  text: string;
}

export interface VersionHeld {
  path: string;
  version: string;
}

function packageJsonVersions(m: Manifest): VersionHeld[] {
  const pkg = JSON.parse(m.text) as { version?: unknown };
  const version = typeof pkg.version === "string" ? pkg.version : "(none)";
  if (m.path === "package.json") {
    return version === "(none)" ? [] : [{ path: m.path, version }];
  }
  return version === PLACEHOLDER ? [] : [{ path: m.path, version }];
}

function cargoLockVersions(m: Manifest): VersionHeld[] {
  const held: VersionHeld[] = [];
  for (const block of m.text.split(/^\[\[package\]\]\s*$/m).slice(1)) {
    if (/^source\s*=/m.test(block)) continue;
    const version = /^version\s*=\s*"([^"]*)"/m.exec(block)?.[1] ?? "(none)";
    if (version !== PLACEHOLDER) {
      const name = /^name\s*=\s*"([^"]*)"/m.exec(block)?.[1] ?? "?";
      held.push({ path: `${m.path} (${name})`, version });
    }
  }
  return held;
}

function packageVersionLine(text: string): string | undefined {
  let own = false;
  for (const line of text.split("\n")) {
    if (line.startsWith("[")) {
      own = line === "[package]" || line === "[workspace.package]";
    } else if (own && /^version[ .]/.test(line)) {
      return line;
    }
  }
  return undefined;
}

function cargoTomlLine(m: Manifest): VersionHeld[] {
  const line = packageVersionLine(m.text);
  if (line === "version.workspace = true") return [];
  if (line === `version = "${PLACEHOLDER}"`) return [];
  return [{ path: m.path, version: line ?? "(no placeholder line)" }];
}

export function versionsHeld(manifests: readonly Manifest[]): VersionHeld[] {
  const held: VersionHeld[] = [];
  for (const m of manifests) {
    if (m.path.endsWith("package.json")) held.push(...packageJsonVersions(m));
    else if (m.path.endsWith("Cargo.lock")) held.push(...cargoLockVersions(m));
    else if (m.path.endsWith("Cargo.toml")) held.push(...cargoTomlLine(m));
  }
  return held;
}

interface CargoPackage {
  name: string;
  version: string;
  manifest_path: string;
}

export function cargoVersionsHeld(dir: string, root: string): VersionHeld[] {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--no-deps", "--offline", "--format-version", "1"],
      { cwd: dir, encoding: "utf8" },
    ),
  ) as { packages: CargoPackage[] };
  return metadata.packages
    .filter((p) => p.version !== PLACEHOLDER)
    .map((p) => ({
      path: `${relative(realpathSync(root), p.manifest_path)} (${p.name})`,
      version: p.version,
    }));
}

const VERSION_TEXT = /\bv?\d+\.\d+\.\d+\b/g;

export function versionsWritten(files: readonly Manifest[]): VersionHeld[] {
  return files.flatMap((f) =>
    [...f.text.matchAll(VERSION_TEXT)].map((match) => ({
      path: f.path,
      version: match[0],
    })),
  );
}

const CONTRACT_FILE = "core/marfa-rules/src/contract.rs";

function publishedDirs(manifests: readonly Manifest[]): string[] {
  const dirs = new Set<string>();
  for (const m of manifests) {
    if (!m.path.endsWith("package.json") || m.path === "package.json") continue;
    const pkg = JSON.parse(m.text) as { private?: boolean };
    if (pkg.private !== true) dirs.add(dirname(m.path));
  }
  for (const dir of cargoDirs(manifests)) {
    const metadata = JSON.parse(
      execFileSync(
        "cargo",
        ["metadata", "--no-deps", "--offline", "--format-version", "1"],
        { cwd: dir, encoding: "utf8" },
      ),
    ) as { packages: (CargoPackage & { publish: string[] | null })[] };
    for (const p of metadata.packages) {
      if (p.publish === null) {
        dirs.add(relative(realpathSync(ROOT), dirname(p.manifest_path)));
      }
    }
  }
  return [...dirs].sort();
}

function publishedReadmes(dirs: readonly string[]): Manifest[] {
  return execFileSync(
    "git",
    ["ls-files", "--", ...dirs.map((dir) => `:(glob)${dir}/**/README*`)],
    { cwd: ROOT, encoding: "utf8" },
  )
    .split("\n")
    .filter((line) => line.length > 0)
    .map((path) => ({ path, text: readFileSync(join(ROOT, path), "utf8") }));
}

function trackedManifests(): Manifest[] {
  const listed = execFileSync(
    "git",
    ["ls-files", "--", "*package.json", "*Cargo.toml", "*Cargo.lock"],
    { cwd: ROOT, encoding: "utf8" },
  )
    .split("\n")
    .filter((line) => line.length > 0);
  return listed.map((path) => ({
    path,
    text: readFileSync(join(ROOT, path), "utf8"),
  }));
}

function cargoDirs(manifests: readonly Manifest[]): string[] {
  return manifests
    .filter((m) => m.path.endsWith("Cargo.toml"))
    .map((m) => dirname(join(ROOT, m.path)));
}

describe("no file holds a version", () => {
  const manifests = trackedManifests();
  const scratch: string[] = [];

  afterEach(() => {
    while (scratch.length > 0) {
      rmSync(scratch.pop()!, { recursive: true, force: true });
    }
  });

  it("finds the manifests, so an empty pass cannot be a missing tree", () => {
    const kinds = new Set(manifests.map((m) => m.path.split("/").pop()));
    expect([...kinds].sort()).toEqual([
      "Cargo.lock",
      "Cargo.toml",
      "package.json",
    ]);
    expect(cargoDirs(manifests).length).toBeGreaterThan(0);
  });

  it("every tracked manifest carries the placeholder", () => {
    expect(versionsHeld(manifests)).toEqual([]);
  });

  it("every crate cargo reads off the tree carries the placeholder", () => {
    for (const dir of cargoDirs(manifests)) {
      expect(cargoVersionsHeld(dir, ROOT), dir).toEqual([]);
    }
  });

  it("finds every published package and its README", () => {
    const dirs = publishedDirs(manifests);
    expect(dirs).toEqual(["packages/client"]);
    expect(publishedReadmes(dirs).map((f) => f.path)).toEqual([
      "packages/client/README.md",
    ]);
  });

  it("no published README and not the contract file writes a product version", () => {
    const files = [
      ...publishedReadmes(publishedDirs(manifests)),
      {
        path: CONTRACT_FILE,
        text: readFileSync(join(ROOT, CONTRACT_FILE), "utf8"),
      },
    ];
    expect(versionsWritten(files)).toEqual([]);
  });

  it("would refuse a version written as text, and not the contract integer", () => {
    expect(
      versionsWritten([
        {
          path: "packages/client/README.md",
          text: "npm install @withmarfa/client@0.0.1\n",
        },
        {
          path: "packages/client/README.md",
          text: "Tagged as v1.2.3.\n",
        },
        {
          path: CONTRACT_FILE,
          text: 'pub const CONTRACT_VERSION: u64 = 1;\npub const BUILD: &str = "0.0.4";\n',
        },
        {
          path: CONTRACT_FILE,
          text: readFileSync(join(ROOT, CONTRACT_FILE), "utf8"),
        },
      ]),
    ).toEqual([
      { path: "packages/client/README.md", version: "0.0.1" },
      { path: "packages/client/README.md", version: "v1.2.3" },
      { path: CONTRACT_FILE, version: "0.0.4" },
    ]);
  });

  it("would refuse a package.json or Cargo.lock that holds a version, or none", () => {
    const held = versionsHeld([
      {
        path: "packages/example/package.json",
        text: JSON.stringify({ name: "@withmarfa/example", version: "0.1.0" }),
      },
      {
        path: "packages/unversioned/package.json",
        text: JSON.stringify({ name: "@withmarfa/unversioned" }),
      },
      {
        path: "package.json",
        text: JSON.stringify({ name: "@marfa/root", version: "0.1.0" }),
      },
      {
        path: "core/Cargo.lock",
        text: '[[package]]\nname = "example"\nversion = "0.1.0"\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n',
      },
    ]);
    expect(held).toEqual([
      { path: "packages/example/package.json", version: "0.1.0" },
      { path: "packages/unversioned/package.json", version: "(none)" },
      { path: "package.json", version: "0.1.0" },
      { path: "core/Cargo.lock (example)", version: "0.1.0" },
    ]);
  });

  it("reads a crate's own version line, never a dependency's", () => {
    expect(
      versionsHeld([
        {
          path: "d/Cargo.toml",
          text: 'package.name = "d"\npackage.version = "1.2.3"\n\n[dependencies.foo]\nversion = "0.0.0"\n',
        },
      ]),
    ).toEqual([{ path: "d/Cargo.toml", version: "(no placeholder line)" }]);
  });

  it("would refuse a Cargo.toml without the line the stamp rewrites", () => {
    expect(
      versionsHeld([
        { path: "a/Cargo.toml", text: '[package]\nname = "a"\n' },
        {
          path: "b/Cargo.toml",
          text: '[package]\nname = "b"\nversion.workspace = true\n',
        },
        {
          path: "c/Cargo.toml",
          text: '[package]\nname = "c"\nversion = "0.0.0"\n',
        },
      ]),
    ).toEqual([{ path: "a/Cargo.toml", version: "(no placeholder line)" }]);
  });

  it("would refuse a crate whose manifest holds a version, however spelled", () => {
    const dir = mkdtempSync(join(tmpdir(), "version-fields-"));
    scratch.push(dir);
    mkdirSync(join(dir, "src"));
    writeFileSync(join(dir, "src", "lib.rs"), "");

    writeFileSync(
      join(dir, "Cargo.toml"),
      '[package] # the crate\nname = "probe"\nedition = "2024"\nversion = "0.1.0"\n',
    );
    expect(cargoVersionsHeld(dir, dir)).toEqual([
      { path: "Cargo.toml (probe)", version: "0.1.0" },
    ]);

    writeFileSync(
      join(dir, "Cargo.toml"),
      'package.name = "probe"\npackage.edition = "2024"\npackage.version = "0.1.0"\n',
    );
    expect(cargoVersionsHeld(dir, dir)).toEqual([
      { path: "Cargo.toml (probe)", version: "0.1.0" },
    ]);

    writeFileSync(
      join(dir, "Cargo.toml"),
      '[package]\nname = "probe"\nedition = "2024"\nversion = "0.0.0"\n',
    );
    expect(cargoVersionsHeld(dir, dir)).toEqual([]);
  });
});
