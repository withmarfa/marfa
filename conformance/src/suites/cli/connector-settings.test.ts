import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connectorBundle,
  connectorKey,
  connectorSection,
  fresh,
  linkedHost,
} from "../../utils/plugin-connector.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";
import { transferKit } from "./transfer-support.js";

// A server of its own: plugins are the instance's.

let server: FreshServer;
let cli: Cli;
let owner: MarfaClient;
let kit: ReturnType<typeof transferKit>;

beforeAll(async () => {
  server = await bootFreshServer("cli-connector-settings");
  const local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const made = await local.createKey({
    label: "cli connector settings",
    source: `cli-connector-settings-owner-${fresh()}`,
    permissions: ["schema.write", "connectors.manage"],
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  cli = new Cli(requireBinary(), server.apiUrl, made.data.key!);
  owner = new MarfaClient({ baseUrl: server.apiUrl, apiKey: made.data.key! });
  kit = transferKit(
    { apiUrl: server.apiUrl },
    tempFolder("marfa-cli-connector-settings-"),
  );
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  kit?.close();
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function installed(): Promise<string> {
  const name = `cli-settings-${fresh()}`;
  const root = name.replaceAll("-", "");
  const bundle = connectorBundle(name, root, name, {
    connector: connectorSection(`${root}.entry`, name, {
      settings: [
        { name: "feed_url", label: "Feed", kind: "text", required: true },
        {
          name: "every",
          label: "Every",
          kind: "number",
          default: 30,
          required: false,
        },
        {
          name: "pictures",
          label: "Pictures",
          kind: "boolean",
          required: false,
        },
        { name: "code", label: "Code", kind: "text", required: false },
        {
          name: "token",
          label: "Token",
          kind: "text",
          secret: true,
          required: true,
        },
        {
          name: "feeds",
          label: "Feeds",
          kind: "text",
          secret: true,
          multiline: true,
          required: false,
        },
      ],
    }),
  });
  const made = await owner.installPlugin(bundle);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return name;
}

type Entry = { name: string; value: unknown; set: boolean };

async function settingOf(name: string, setting: string): Promise<Entry> {
  const read = await owner.getConnectorSettings(name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return (read.data.settings as Entry[]).find((held) => held.name === setting)!;
}

/** A secret as the connector itself reads it. */
async function opened(name: string, setting: string): Promise<unknown> {
  const host = await linkedHost(server, `cli ${fresh()}`);
  expect((await owner.assignConnector(name, host.id)).status).toBe(200);
  const connector = await connectorKey(server, host, name);
  const registered = await connector.client.registerConnector({ name });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  const own = await connector.client.readOwnConnectorSettings(
    registered.data.id,
  );
  expect(own.status, JSON.stringify(own.error)).toBe(200);
  return (own.data.settings as Entry[]).find((held) => held.name === setting)
    ?.value;
}

/** A CLI whose requests pass a front that keeps the body of each settings PATCH. */
async function counted(
  name: string,
): Promise<{ cli: Cli; patches: Record<string, unknown>[] }> {
  const patches: Record<string, unknown>[] = [];
  const proxy = await kit.front({
    before: async (method, path, sent) => {
      if (method === "PATCH" && path === `/plugins/${name}/connector/settings`)
        patches.push(JSON.parse(sent.body) as Record<string, unknown>);
    },
  });
  return { cli: cli.at(proxy), patches };
}

describe("a connector's settings from the terminal", () => {
  it("lists and sets a connector's settings, each value sent as its kind, and refuses a secret named with --set", async () => {
    const name = await installed();
    const listed = await cli.run(["plugins", "settings", name]);
    expect(listed.code, listed.stderr).toBe(0);
    for (const setting of ["feed_url", "every", "pictures", "code", "token"]) {
      expect(listed.stdout).toContain(setting);
    }
    expect(listed.stdout).toContain("30");

    const through = await counted(name);
    const set = await through.cli.json<{ settings: Entry[] }>([
      "plugins",
      "settings",
      name,
      "--set",
      "feed_url=https://cli.example.test/feed?a=b",
      "--set",
      "every=12.5",
      "--set",
      "pictures=true",
      "--set",
      "code=0042",
    ]);
    expect(through.patches).toEqual([
      {
        feed_url: "https://cli.example.test/feed?a=b",
        every: 12.5,
        pictures: true,
        code: "0042",
      },
    ]);
    expect(set.settings.find((held) => held.name === "every")?.value).toBe(
      12.5,
    );
    expect(await settingOf(name, "feed_url")).toMatchObject({
      value: "https://cli.example.test/feed?a=b",
      set: true,
    });
    expect((await settingOf(name, "pictures")).value).toBe(true);
    expect((await settingOf(name, "code")).value).toBe("0042");

    const wrongKind = await cli.refused([
      "plugins",
      "settings",
      name,
      "--set",
      "every=often",
    ]);
    expect(wrongKind.code).toBe(2);
    expect((await settingOf(name, "every")).value).toBe(12.5);

    const secret = `argument-${randomUUID()}`;
    const named = await through.cli.run([
      "--json",
      "plugins",
      "settings",
      name,
      "--set",
      `token=${secret}`,
    ]);
    expect(named.code).toBe(2);
    const envelope = JSON.parse(named.stderr.trim().split("\n").at(-1)!) as {
      error: { code: string; message: string };
    };
    expect(envelope.error.code).toBe("usage");
    expect(envelope.error.message).toContain("marfa plugins secret");
    expect(named.stdout + named.stderr).not.toContain(secret);
    expect(through.patches).toHaveLength(1);
  });

  it("clears any setting with --clear, a secret too, in the one request that carries --set, and refuses a name not declared or given to both", async () => {
    const name = await installed();
    const set = await cli.run([
      "plugins",
      "settings",
      name,
      "--set",
      "every=12",
      "--set",
      "code=0042",
    ]);
    expect(set.code, set.stderr).toBe(0);
    const token = await cli.run(["plugins", "secret", name, "token"], {
      stdin: `secret-${randomUUID()}\n`,
    });
    expect(token.code, token.stderr).toBe(0);
    expect((await settingOf(name, "token")).set).toBe(true);

    const through = await counted(name);
    const cleared = await through.cli.run([
      "plugins",
      "settings",
      name,
      "--clear",
      "every",
      "--clear",
      "code",
      "--set",
      "pictures=true",
    ]);
    expect(cleared.code, cleared.stderr).toBe(0);
    expect(through.patches).toEqual([
      { every: null, code: null, pictures: true },
    ]);
    expect(cleared.stdout).toContain("30 (default)");
    expect(await settingOf(name, "every")).toMatchObject({
      value: 30,
      set: false,
    });
    expect(await settingOf(name, "code")).toMatchObject({
      value: null,
      set: false,
    });
    expect((await settingOf(name, "pictures")).value).toBe(true);

    const secret = await through.cli.run([
      "plugins",
      "settings",
      name,
      "--clear",
      "token",
      "--set",
      "code=0043",
    ]);
    expect(secret.code, secret.stderr).toBe(0);
    expect(through.patches.slice(1)).toEqual([{ token: null, code: "0043" }]);
    expect((await settingOf(name, "token")).set).toBe(false);
    expect((await settingOf(name, "code")).value).toBe("0043");

    for (const undeclared of [
      ["--clear", "often"],
      ["--set", "often=5"],
    ]) {
      const refused = await through.cli.refused([
        "plugins",
        "settings",
        name,
        ...undeclared,
      ]);
      expect(refused.code).toBe(2);
      expect(refused.envelope.error.code).toBe("usage");
    }

    const both = await through.cli.refused([
      "plugins",
      "settings",
      name,
      "--set",
      "every=5",
      "--set",
      "pictures=false",
      "--clear",
      "every",
    ]);
    expect(both.code).toBe(2);
    expect(both.envelope.error.code).toBe("usage");
    expect(through.patches).toHaveLength(2);
  });

  it("sets a secret from standard input without printing it, clears it with --clear, and refuses one given as an argument", async () => {
    const name = await installed();
    const secret = `stdin-${randomUUID()}`;
    const argued = await cli.run([
      "--json",
      "plugins",
      "secret",
      name,
      "token",
      secret,
    ]);
    expect(argued.code).toBe(2);
    expect(argued.stdout + argued.stderr).not.toContain(secret);
    expect((await settingOf(name, "token")).set).toBe(false);

    const set = await cli.run(["plugins", "secret", name, "token"], {
      stdin: `${secret}\n`,
    });
    expect(set.code, set.stderr).toBe(0);
    expect(set.stdout + set.stderr).not.toContain(secret);
    expect(await settingOf(name, "token")).toMatchObject({
      value: null,
      set: true,
    });
    const listed = await cli.run(["--json", "plugins", "settings", name]);
    expect(listed.code, listed.stderr).toBe(0);
    expect(listed.stdout + listed.stderr).not.toContain(secret);

    expect(await opened(name, "token")).toBe(secret);

    const cleared = await cli.run(
      ["plugins", "secret", name, "token", "--clear"],
      {
        stdin: "never read\n",
      },
    );
    expect(cleared.code, cleared.stderr).toBe(0);
    expect((await settingOf(name, "token")).set).toBe(false);
  });

  it("keeps a secret hidden when it is typed after Ctrl-Z, which suspends nothing at the prompt", async () => {
    const name = await installed();
    const secret = `token-${randomUUID()}`;
    const ran = await cli.runInShell(
      ["plugins", "secret", name, "token"],
      [["Value for token", `\u001a${secret}`]],
    );
    expect(ran.stdout).not.toContain(secret);
    expect(ran.code, ran.stdout).toBe(0);
    expect(await opened(name, "token")).toBe(secret);
  });

  it("gives a secret of one line the first line pasted at a terminal and throws the rest away, saying so, and one of many lines every line", async () => {
    const [line, rest] = [`token-${randomUUID()}`, `left-${randomUUID()}`];
    for (const how of ["pasted", "pasted unmarked"] as const) {
      const name = await installed();
      const ran = await cli.runInShell(
        ["plugins", "secret", name, "token"],
        [["Value for token", `${line}\n${rest}\n`, how]],
      );
      expect(ran.code, ran.stdout).toBe(0);
      expect(ran.stdout).not.toContain(line);
      expect(ran.stdout).not.toContain(rest);
      expect(ran.stdout).toContain(
        "Only the first line was kept. The rest was thrown away.",
      );
      expect(await opened(name, "token"), how).toBe(line);
    }

    const name = await installed();
    const many = await cli.runInShell(
      ["plugins", "secret", name, "feeds"],
      [
        ["Value for feeds", `${line}\n\n${rest}\n`, "pasted"],
        ["", ""],
      ],
    );
    expect(many.code, many.stdout).toBe(0);
    expect(many.stdout).not.toContain(rest);
    expect(many.stdout).not.toContain("thrown away");
    expect(await opened(name, "feeds")).toBe(`${line}\n\n${rest}`);
  });
});
