import { createHash, randomUUID } from "node:crypto";
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { MarfaClient } from "../../client/api.js";
import { Cli, cliContext, type CliContext, requireBinary } from "./harness.js";

let c: CliContext;
let root: string;

interface Plugin {
  name: string;
  version: string;
  outcome?: string;
  types: string[];
  fingerprint: string;
}

function sha256(bytes: string | Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function manifest(name: string): Record<string, unknown> {
  return {
    name,
    title: "Terminal plugin",
    description: "A plugin the terminal installs.",
    mark: "lucide:terminal",
    maker: "Marfa",
    marfa: "0.0.1",
  };
}

function definition(id: string): Record<string, unknown> {
  return {
    id,
    description: "A thing the terminal installs.",
    fields: { title: { type: "string" } },
  };
}

function bundleOf(name: string, id: string, version: string) {
  return {
    format: 1,
    ...manifest(name),
    version,
    types: [definition(id)],
    edge_types: [],
  };
}

function sourceFolder(name: string, id: string): string {
  const folder = join(tempFolder("marfa-plugin-source-"), name);
  mkdirSync(join(folder, "types"), { recursive: true });
  writeFileSync(join(folder, "plugin.json"), JSON.stringify(manifest(name)));
  writeFileSync(
    join(folder, "types", `${id}.json`),
    JSON.stringify(definition(id)),
  );
  writeFileSync(join(folder, "types", `${id}.md`), "Use it for things.\n");
  return folder;
}

beforeAll(async () => {
  c = await cliContext("plugins");
  root = c.ctx.runId;
});

afterAll(async () => {
  for (const name of [`${root}-file`, `${root}-folder`]) {
    await c.cli.run(["plugins", "remove", name]);
  }
  await cleanup(c.ctx);
});

describe("plugins from the terminal", () => {
  it("installs a plugin from a bundle file and from a source folder, and lists, reads and removes it", async () => {
    const fileType = `${root}.file-thing`;
    const folderType = `${root}.folder-thing`;
    trackType(c.ctx, fileType);
    trackType(c.ctx, folderType);
    const file = join(tempFolder("marfa-plugin-bundle-"), "file.plugin.json");
    // Spacing JSON.stringify would not write, so a body sent as re-serialized JSON differs.
    const written = `${JSON.stringify(bundleOf(`${root}-file`, fileType, "1.0.0"), null, 3)}\n\n`;
    writeFileSync(file, written);
    const fromFile = await c.cli.json<Plugin>(["plugins", "install", file]);
    expect(fromFile).toMatchObject({
      name: `${root}-file`,
      version: "1.0.0",
      outcome: "installed",
      types: [fileType],
    });
    expect(fromFile.fingerprint).toBe(sha256(readFileSync(file)));
    const folder = sourceFolder(`${root}-folder`, folderType);
    const output = tempFolder("marfa-plugin-built-");
    await c.cli.json([
      "plugins",
      "bundle",
      folder,
      "--version",
      "2.1.0",
      "--output",
      output,
    ]);
    const built = sha256(
      readFileSync(join(output, `${root}-folder.plugin.json`)),
    );
    const installing = await c.cli.run([
      "--json",
      "plugins",
      "install",
      folder,
      "--version",
      "2.1.0",
    ]);
    expect(installing.code, installing.stderr).toBe(0);
    const fromFolder = JSON.parse(installing.stdout) as Plugin;
    expect(fromFolder).toMatchObject({ version: "2.1.0", types: [folderType] });
    expect(fromFolder.fingerprint).toBe(built);
    expect(installing.stderr).toContain(built);
    const read = await c.cli.json<{ guidance?: string; provenance: unknown }>([
      "types",
      "get",
      folderType,
    ]);
    expect(read.guidance).toBe("Use it for things.");
    expect(read.provenance).toMatchObject({
      origin: "plugin",
      plugin: { name: `${root}-folder`, version: "2.1.0" },
    });
    const listed = await c.cli.json<{ data: Plugin[] }>(["plugins", "list"]);
    expect(listed.data.map((held) => held.name)).toEqual(
      expect.arrayContaining([`${root}-file`, `${root}-folder`]),
    );
    const got = await c.cli.json<Plugin>(["plugins", "get", `${root}-file`]);
    expect(got.version).toBe("1.0.0");
    const removed = await c.cli.json<{ kept: { types: string[] } }>([
      "plugins",
      "remove",
      `${root}-file`,
    ]);
    expect(removed.kept.types).toEqual([fileType]);
    const gone = await c.cli.refused(["plugins", "get", `${root}-file`]);
    expect(gone.code).toBe(1);
    expect(gone.envelope.error.code).toBe("not_found");
    expect(
      (await c.cli.json<{ id: string }>(["types", "get", fileType])).id,
    ).toBe(fileType);
  });

  it("says an edited folder is installed with other contents and names the version that installs it", async () => {
    const suffix = randomUUID().slice(0, 8);
    const name = `${root}-edited-${suffix}`;
    const type = `${root}.edited-${suffix}`;
    trackType(c.ctx, type);
    const folder = sourceFolder(name, type);
    const first = await c.cli.json<Plugin>(["plugins", "install", folder]);
    expect(first).toMatchObject({ version: "0.0.0", outcome: "installed" });
    const again = await c.cli.json<Plugin>(["plugins", "install", folder]);
    expect(again).toMatchObject({ outcome: "unchanged" });
    expect(again.fingerprint).toBe(first.fingerprint);
    const edit = (text: string) =>
      writeFileSync(join(folder, "types", `${type}.md`), text);
    edit("Use it for more.\n");

    const text = await c.cli.run(["plugins", "install", folder]);
    expect(text.code).toBe(1);
    const lines = text.stderr.trim().split("\n");
    const refusal = lines.find((line) =>
      line.includes("plugin_version_installed"),
    );
    expect(refusal).toContain(
      `${name} 0.0.0 is installed with other contents.`,
    );
    expect(refusal).not.toContain("--version");
    expect(lines.at(-1)).toBe(
      `  marfa plugins install ${folder} --version 0.0.1`,
    );

    const json = await c.cli.refused(["plugins", "install", folder]);
    expect(json.envelope.error.server?.code).toBe("plugin_version_installed");
    expect(json.envelope.error.message).toContain(
      `${name} 0.0.0 is installed with other contents.`,
    );
    expect(json.envelope.error.message).not.toContain("--version");
    const held = await c.cli.json<Plugin>(["plugins", "get", name]);
    expect(held.fingerprint).toBe(first.fingerprint);

    const next = await c.cli.json<Plugin>([
      "plugins",
      "install",
      folder,
      "--version",
      "0.0.1",
    ]);
    expect(next).toMatchObject({ version: "0.0.1", outcome: "updated" });

    edit("Use it for even more.\n");
    const older = await c.cli.run(["plugins", "install", folder]);
    expect(older.code).toBe(1);
    expect(older.stderr).toContain("plugin_version_older");
    expect(older.stderr.trim().split("\n").at(-1)).toBe(
      `  marfa plugins install ${folder} --version 0.0.2`,
    );

    const spaced = join(dirname(folder), "my edited plugin");
    cpSync(folder, spaced, { recursive: true });
    const aimed = await c.cli.run([
      "--url",
      c.cli.url,
      "plugins",
      "install",
      spaced,
    ]);
    expect(aimed.code).toBe(1);
    expect(aimed.stderr.trim().split("\n").at(-1)).toBe(
      `  marfa --url ${c.cli.url} plugins install '${spaced}' --version 0.0.2`,
    );
    await c.cli.run(["plugins", "remove", name]);
  });

  it("sets a connector's mapping from a YAML file at the version read, shows it, refuses a stale version and counts a rewrite", async () => {
    const name = `${root}-mapped`;
    const source = `clim${root.replaceAll(/[^a-z0-9]/g, "").slice(-10)}`;
    const folder = tempFolder("marfa-plugin-mapping-");
    const bundle = join(folder, `${name}.plugin.json`);
    writeFileSync(
      bundle,
      JSON.stringify({
        ...bundleOf(name, `${source}.issue`, "1.0.0"),
        connector: {
          source,
          source_name: "Issues",
          kinds: [{ name: "issue", type: `${source}.issue`, direction: "in" }],
          runs: { on: "host" },
        },
      }),
    );
    const minted = await new MarfaClient({
      baseUrl: c.apiUrl,
      controlSocket: process.env.MARFA_CONTROL_SOCKET,
    }).createKey({
      label: "plugins mapping",
      source: `${source}-owner`,
      permissions: ["schema.write", "connectors.manage"],
      type_permissions: { [`${source}.*`]: "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const owner = new Cli(requireBinary(), c.apiUrl, minted.data.key);
    try {
      await owner.json(["plugins", "install", bundle]);
      const shown = await owner.json<{
        version: number;
        kinds: Record<string, { tier: string; target_type: string }>;
      }>(["plugins", "mapping", "show", name]);
      expect(shown.version).toBe(0);
      expect(shown.kinds.issue?.tier).toBe("feed");

      const yaml = join(folder, "mapping.yaml");
      writeFileSync(yaml, "kinds:\n  issue:\n    tier: library\n");
      const set = await owner.json<{
        version: number;
        kinds: Record<string, { tier: string; target_type: string }>;
      }>(["plugins", "mapping", "set", name, yaml]);
      expect(set.version).toBe(1);
      expect(set.kinds.issue).toMatchObject({
        tier: "library",
        target_type: `${source}.issue`,
      });

      const stale = join(folder, "stale.json");
      writeFileSync(
        stale,
        JSON.stringify({ version: 0, kinds: { issue: { tier: "feed" } } }),
      );
      const refused = await owner.refused([
        "plugins",
        "mapping",
        "set",
        name,
        stale,
      ]);
      expect(refused.envelope.error.server?.code).toBe(
        "connector_mapping_stale",
      );
      const kept = await owner.json<{ version: number }>([
        "plugins",
        "mapping",
        "show",
        name,
      ]);
      expect(kept.version).toBe(1);

      const counted = await owner.json<{
        dry_run: boolean;
        kinds: Record<string, { count: number }>;
      }>(["plugins", "mapping", "rewrite", name, "--dry-run"]);
      expect(counted.dry_run).toBe(true);
      expect(counted.kinds.issue?.count).toBe(0);
    } finally {
      await owner.run(["plugins", "remove", name]);
      await new MarfaClient({
        baseUrl: c.apiUrl,
        controlSocket: process.env.MARFA_CONTROL_SOCKET,
      }).revokeKey(minted.data.id);
    }
  });

  it("sets where a kind's tags land and whether its favorites carry from a YAML file, shows both, and refuses a tags field the type does not hold", async () => {
    const name = `${root}-tagged`;
    const source = `clit${root.replaceAll(/[^a-z0-9]/g, "").slice(-10)}`;
    const folder = tempFolder("marfa-plugin-tags-");
    const bundle = join(folder, `${name}.plugin.json`);
    const type = `${source}.bookmark`;
    writeFileSync(
      bundle,
      JSON.stringify({
        ...bundleOf(name, type, "1.0.0"),
        types: [
          {
            ...definition(type),
            fields: {
              title: { type: "string" },
              keywords: { type: "array", items_type: "string" },
              note: { type: "string" },
            },
          },
        ],
        connector: {
          source,
          source_name: "Bookmarks",
          kinds: [
            {
              name: "bookmark",
              type,
              direction: "in",
              tags: true,
              favorite: true,
            },
          ],
          runs: { on: "host" },
        },
      }),
    );
    const minted = await new MarfaClient({
      baseUrl: c.apiUrl,
      controlSocket: process.env.MARFA_CONTROL_SOCKET,
    }).createKey({
      label: "plugins mapping tags",
      source: `${source}-owner`,
      permissions: ["schema.write", "connectors.manage"],
      type_permissions: { [`${source}.*`]: "write" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const owner = new Cli(requireBinary(), c.apiUrl, minted.data.key);
    interface Shown {
      version: number;
      kinds: Record<
        string,
        {
          tags?: unknown;
          favorite?: boolean;
          fields: Record<string, unknown>;
        }
      >;
    }
    try {
      await owner.json(["plugins", "install", bundle]);
      const shown = await owner.json<Shown>([
        "plugins",
        "mapping",
        "show",
        name,
      ]);
      expect(shown.kinds.bookmark).toMatchObject({
        tags: "marfa",
        favorite: true,
      });

      const yaml = join(folder, "mapping.yaml");
      writeFileSync(
        yaml,
        "kinds:\n  bookmark:\n    tags:\n      field: keywords\n    favorite: false\n",
      );
      const set = await owner.json<Shown>([
        "plugins",
        "mapping",
        "set",
        name,
        yaml,
      ]);
      expect(set.version).toBe(1);
      expect(set.kinds.bookmark?.tags).toEqual({ field: "keywords" });
      expect(set.kinds.bookmark?.favorite).toBe(false);
      expect(set.kinds.bookmark?.fields).toHaveProperty("title");
      expect(set.kinds.bookmark?.fields).not.toHaveProperty("keywords");
      const kept = await owner.json<Shown>([
        "plugins",
        "mapping",
        "show",
        name,
      ]);
      expect(kept.kinds.bookmark).toEqual(set.kinds.bookmark);

      const wrong = join(folder, "wrong.json");
      writeFileSync(
        wrong,
        JSON.stringify({
          version: 1,
          kinds: { bookmark: { tags: { field: "note" } } },
        }),
      );
      const refused = await owner.refused([
        "plugins",
        "mapping",
        "set",
        name,
        wrong,
      ]);
      expect(refused.envelope.error.server?.code).toBe("validation_error");
      expect(JSON.stringify(refused.envelope)).toContain(
        "/kinds/bookmark/tags/field",
      );
    } finally {
      await owner.run(["plugins", "remove", name]);
      await new MarfaClient({
        baseUrl: c.apiUrl,
        controlSocket: process.env.MARFA_CONTROL_SOCKET,
      }).revokeKey(minted.data.id);
    }
  });
});
