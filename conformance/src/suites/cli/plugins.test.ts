import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type IncomingHttpHeaders, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { dirname, join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { MarfaClient } from "../../client/api.js";
import { Cli, cliContext, type CliContext, requireBinary } from "./harness.js";

/**
 * An owner installs a plugin from the terminal: from a bundle file, from a
 * source folder, and by name from a release this file serves itself, never
 * from the plugins repository.
 */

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

/** A source folder holding `plugin.json` and one type with its guidance. */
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

interface Asked {
  path: string;
  headers: IncomingHttpHeaders;
}

/** A release on a local port serving `files` by name, keeping what it was asked. */
async function release(
  files: Record<string, string>,
): Promise<{ url: string; asked: Asked[]; server: Server }> {
  const asked: Asked[] = [];
  const server = createServer((request, response) => {
    const path = request.url ?? "";
    asked.push({ path, headers: request.headers });
    const body = files[path.replace(/^\/download\//, "")];
    if (body === undefined) {
      response.writeHead(404).end();
      return;
    }
    response.writeHead(200, { "content-type": "application/json" }).end(body);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  return { url: `http://127.0.0.1:${String(port)}/download`, asked, server };
}

beforeAll(async () => {
  c = await cliContext("plugins");
  root = c.ctx.runId;
});

afterAll(async () => {
  for (const name of [`${root}-file`, `${root}-folder`, `${root}-named`]) {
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
        "kinds.bookmark.tags.field",
      );
    } finally {
      await owner.run(["plugins", "remove", name]);
      await new MarfaClient({
        baseUrl: c.apiUrl,
        controlSocket: process.env.MARFA_CONTROL_SOCKET,
      }).revokeKey(minted.data.id);
    }
  });

  it("installs a plugin by name from a release's index, checking its SHA-256, and sends no credential", async () => {
    const name = `${root}-named`;
    const id = `${root}.named-thing`;
    trackType(c.ctx, id);
    const bundle = `${JSON.stringify(bundleOf(name, id, "3.0.0"), null, 1)}\n`;
    const digest = createHash("sha256").update(bundle).digest("hex");
    const index = JSON.stringify({
      format: 1,
      plugins: [
        {
          ...manifest(name),
          version: "3.0.0",
          has_connector: false,
          bundle: `${name}.plugin.json`,
          sha256: digest,
        },
      ],
    });
    const served = await release({
      "plugins.json": index,
      [`${name}.plugin.json`]: bundle,
    });
    try {
      const installed = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: served.url })
        .json<Plugin>(["plugins", "install", name]);
      expect(installed).toMatchObject({ name, version: "3.0.0", types: [id] });
      expect(installed.fingerprint).toBe(digest);
      expect(served.asked.map((asked) => asked.path)).toEqual([
        "/download/plugins.json",
        `/download/${name}.plugin.json`,
      ]);
      for (const asked of served.asked) {
        expect(asked.headers.authorization).toBeUndefined();
        expect(asked.headers.cookie).toBeUndefined();
      }
    } finally {
      served.server.close();
    }
  });

  it("installs a name from the release though a folder of that name is beside it, and installs the folder as ./name", async () => {
    const name = `${root}-beside`;
    const id = `${root}.beside-thing`;
    trackType(c.ctx, id);
    const here = dirname(sourceFolder(name, id));
    const bundle = JSON.stringify(bundleOf(name, id, "3.0.0"));
    const served = await release({
      "plugins.json": JSON.stringify({
        format: 1,
        plugins: [
          {
            ...manifest(name),
            version: "3.0.0",
            has_connector: false,
            bundle: `${name}.plugin.json`,
            sha256: sha256(bundle),
          },
        ],
      }),
      [`${name}.plugin.json`]: bundle,
    });
    const cli = c.cli.withEnv({ MARFA_PLUGINS_URL: served.url });
    try {
      const named = await cli.run(["--json", "plugins", "install", name], {
        cwd: here,
      });
      expect(named.code, named.stderr).toBe(0);
      expect((JSON.parse(named.stdout) as Plugin).fingerprint).toBe(
        sha256(bundle),
      );
      expect(named.stderr).toContain(
        `Installing ${name} from the release; give the folder here as ./${name} to install it.`,
      );

      const versioned = await cli.run(
        ["plugins", "install", name, "--version", "3.1.0"],
        { cwd: here },
      );
      expect(versioned.code, versioned.stdout).toBe(2);
      expect(versioned.stderr).toContain(`./${name}`);
      // The two requests of the install above, and none for the refusal.
      expect(served.asked).toHaveLength(2);

      const folder = await cli.run(
        ["--json", "plugins", "install", `./${name}`, "--version", "3.1.0"],
        { cwd: here },
      );
      expect(folder.code, folder.stderr).toBe(0);
      expect((JSON.parse(folder.stdout) as Plugin).version).toBe("3.1.0");

      expect((await c.cli.run(["plugins", "remove", name])).code).toBe(0);
      const beside = tempFolder("marfa-plugin-file-");
      writeFileSync(join(beside, name), "not a bundle");
      const overFile = await cli.run(["plugins", "install", name], {
        cwd: beside,
      });
      expect(overFile.code, overFile.stderr).toBe(0);
      expect(overFile.stderr).toContain(
        `Installing ${name} from the release; give the file here as ./${name} to install it.`,
      );

      expect((await c.cli.run(["plugins", "remove", name])).code).toBe(0);
      const alone = await cli.run(["plugins", "install", name], {
        cwd: tempFolder("marfa-plugin-empty-"),
      });
      expect(alone.code, alone.stderr).toBe(0);
      expect(alone.stderr).not.toContain(`./${name}`);
    } finally {
      served.server.close();
      await c.cli.run(["plugins", "remove", name]);
    }
  });

  it("says how to name a local folder when the release lists no plugin of that name", async () => {
    const name = `${root}-unlisted`;
    const here = dirname(sourceFolder(name, `${root}.unlisted-thing`));
    const served = await release({
      "plugins.json": JSON.stringify({ format: 1, plugins: [] }),
    });
    const cli = c.cli.withEnv({ MARFA_PLUGINS_URL: served.url });
    try {
      const refused = await cli.run(["plugins", "install", name], {
        cwd: here,
      });
      expect(refused.code, refused.stdout).toBe(3);
      expect(refused.stderr).toContain(`lists no plugin named ${name}`);
      expect(refused.stderr).toContain(`./${name}`);

      const absent = await cli.run(["plugins", "install", name], {
        cwd: tempFolder("marfa-plugin-empty-"),
      });
      expect(absent.code, absent.stdout).toBe(3);
      expect(absent.stderr).not.toContain(`./${name}`);
    } finally {
      served.server.close();
    }
  });

  it("refuses a plugins address carrying a user name or password before it fetches, printing and sending neither", async () => {
    const name = `${root}-credentialed`;
    const id = `${root}.credentialed-thing`;
    trackType(c.ctx, id);
    const bundle = JSON.stringify(bundleOf(name, id, "1.0.0"));
    const served = await release({
      "plugins.json": JSON.stringify({
        format: 1,
        plugins: [
          {
            ...manifest(name),
            version: "1.0.0",
            has_connector: false,
            bundle: `${name}.plugin.json`,
            sha256: createHash("sha256").update(bundle).digest("hex"),
          },
        ],
      }),
      [`${name}.plugin.json`]: bundle,
    });
    const secret = "hunter2-plugins-secret";
    try {
      const carrying = served.url.replace(
        "http://",
        `http://reader:${secret}@`,
      );
      const refused = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: carrying })
        .run(["--json", "plugins", "install", name]);
      expect(refused.code).not.toBe(0);
      expect(refused.stderr).toContain("user name or password");
      expect(refused.stderr + refused.stdout).not.toContain(secret);
      expect(served.asked).toEqual([]);
      const malformed = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: `http://reader:${secret}@[not-a-host` })
        .run(["--json", "plugins", "install", name]);
      expect(malformed.code).not.toBe(0);
      expect(malformed.stderr).toContain("MARFA_PLUGINS_URL");
      expect(malformed.stderr + malformed.stdout).not.toContain(secret);
      // The witness: the same release without the user info installs.
      const installed = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: served.url })
        .json<Plugin>(["plugins", "install", name]);
      expect(installed).toMatchObject({ name, version: "1.0.0" });
      expect(served.asked).toHaveLength(2);
    } finally {
      served.server.close();
      await c.cli.run(["plugins", "remove", name]);
    }
  });

  it("refuses a plugins address that is not text before it fetches, naming the variable and printing no value", async () => {
    const name = `${root}-undecodable`;
    const id = `${root}.undecodable-thing`;
    trackType(c.ctx, id);
    const bundle = JSON.stringify(bundleOf(name, id, "1.0.0"));
    const served = await release({
      "plugins.json": JSON.stringify({
        format: 1,
        plugins: [
          {
            ...manifest(name),
            version: "1.0.0",
            has_connector: false,
            bundle: `${name}.plugin.json`,
            sha256: sha256(bundle),
          },
        ],
      }),
      [`${name}.plugin.json`]: bundle,
    });
    try {
      const refused = await c.cli.run(["--json", "plugins", "install", name], {
        undecodable: { name: "MARFA_PLUGINS_URL", text: served.url },
      });
      expect(refused.code).toBe(1);
      expect(refused.stderr).toContain("MARFA_PLUGINS_URL");
      expect(refused.stderr + refused.stdout).not.toContain(served.url);
      expect(served.asked).toEqual([]);
      // The witness: the same address as text installs, so a request was producible.
      const installed = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: served.url })
        .json<Plugin>(["plugins", "install", name]);
      expect(installed).toMatchObject({ name, version: "1.0.0" });
      expect(served.asked).toHaveLength(2);
    } finally {
      served.server.close();
      await c.cli.run(["plugins", "remove", name]);
    }
  });

  it("refuses a bundle whose SHA-256 is not the one the index lists, exiting 3 with plugins_unreachable and installing nothing", async () => {
    const name = `${root}-tampered`;
    const id = `${root}.tampered-thing`;
    const bundle = JSON.stringify(bundleOf(name, id, "1.0.0"));
    const served = await release({
      "plugins.json": JSON.stringify({
        format: 1,
        plugins: [
          {
            ...manifest(name),
            version: "1.0.0",
            has_connector: false,
            bundle: `${name}.plugin.json`,
            sha256: "0".repeat(64),
          },
        ],
      }),
      [`${name}.plugin.json`]: bundle,
    });
    try {
      const refused = await c.cli
        .withEnv({ MARFA_PLUGINS_URL: served.url })
        .refused(["plugins", "install", name]);
      expect(refused.code).toBe(3);
      expect(refused.envelope.error.code).toBe("plugins_unreachable");
      expect(refused.envelope.error.message).toContain("SHA-256");
    } finally {
      served.server.close();
    }
    const missing = await c.cli.refused(["plugins", "get", name]);
    expect(missing.envelope.error.code).toBe("not_found");
  });
});
