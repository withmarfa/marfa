import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connectorBundle,
  fresh,
  linkedHost,
} from "../../utils/plugin-connector.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own: hosts are the instance's.

let server: FreshServer;
let cli: Cli;
// Adding or relinking a host needs a recent sign-in, which a key never has.
let onSocket: Cli;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("cli-connector-hosts");
  const local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const made = await local.createKey({
    label: "cli connector hosts",
    source: `cli-connector-hosts-owner-${fresh()}`,
    permissions: ["schema.write", "connectors.manage", "keys.manage"],
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  cli = new Cli(requireBinary(), server.apiUrl, made.data.key!);
  onSocket = cli.viaSocket(server.controlSocket);
  owner = new MarfaClient({ baseUrl: server.apiUrl, apiKey: made.data.key! });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function bundleFile(
  name: string,
  fields: Record<string, unknown> = {},
): string {
  const root = name.replaceAll("-", "");
  const file = join(
    tempFolder("marfa-connector-bundle-"),
    `${name}.plugin.json`,
  );
  writeFileSync(
    file,
    JSON.stringify(connectorBundle(name, root, name, fields)),
  );
  return file;
}

// A way to the server that notes each request, and can refuse an assignment.
async function between(refuseAssignment = false): Promise<{
  url: string;
  sent: string[];
  stop: () => Promise<void>;
}> {
  const sent: string[] = [];
  const listener = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const path = request.url ?? "/";
      sent.push(`${request.method} ${path}`);
      if (refuseAssignment && request.method === "PUT") {
        const served = await fetch(`${server.apiUrl}/`);
        response.writeHead(503, {
          "content-type": "application/json",
          "x-marfa-contract": served.headers.get("x-marfa-contract")!,
        });
        response.end(
          JSON.stringify({
            error: { code: "unavailable", message: "Try again." },
          }),
        );
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          typeof held === "string" &&
          !["host", "connection", "content-length"].includes(name)
        )
          headers.set(name, held);
      const upstream = await fetch(`${server.apiUrl}${path}`, {
        method: request.method,
        headers,
        ...(chunks.length === 0 ? {} : { body: Buffer.concat(chunks) }),
      });
      const answer = Buffer.from(await upstream.arrayBuffer());
      const returned: Record<string, string> = {};
      upstream.headers.forEach((value, name) => {
        if (
          !["content-length", "content-encoding", "transfer-encoding"].includes(
            name,
          )
        )
          returned[name] = value;
      });
      response.writeHead(upstream.status, returned);
      response.end(answer);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  const { port } = listener.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${String(port)}`,
    sent,
    stop: async () => {
      listener.closeAllConnections();
      await new Promise<void>((resolve) => listener.close(() => resolve()));
    },
  };
}

function cells(table: string): string[][] {
  return table
    .trimEnd()
    .split("\n")
    .map((line) => line.split(/ {2,}/));
}

async function removeEveryHost(): Promise<void> {
  const listed = await owner.listConnectorHosts();
  for (const host of listed.data.data) {
    await owner.removeConnectorHost(host.id);
  }
}

describe("connector hosts from the terminal", () => {
  it("makes, lists, reads, links and removes a host, printing its one-time link", async () => {
    await removeEveryHost();
    const name = `Studio ${fresh()}`;
    const added = await onSocket.run(["hosts", "add", name]);
    expect(added.code, added.stderr).toBe(0);
    const link = added.stdout.match(/\S+\/connect#\S+/)?.[0];
    expect(link, added.stdout).toBeDefined();
    const json = await cli.run(["--json", "hosts", "list"]);
    expect(json.code, json.stderr).toBe(0);
    const hosts = JSON.parse(json.stdout) as {
      data: { id: string; name: string }[];
    };
    const id = hosts.data.find((host) => host.name === name)?.id;
    expect(id).toBeDefined();
    const read = await cli.run(["--json", "hosts", "get", name]);
    expect(read.code, read.stderr).toBe(0);
    expect(JSON.parse(read.stdout).id).toBe(id);
    const relinked = await onSocket.run(["hosts", "link", name]);
    expect(relinked.code, relinked.stderr).toBe(0);
    const fresh_link = relinked.stdout.match(/\S+\/connect#\S+/)?.[0];
    expect(fresh_link).toBeDefined();
    expect(fresh_link).not.toBe(link);
    const code = fresh_link!.split("#")[1]!;
    expect((await owner.redeemConnectorLink({ code })).status).toBe(201);
    const unknown = await cli.run(["hosts", "get", "no such host"]);
    expect(unknown.code).not.toBe(0);
    expect(unknown.stderr).toContain("no connector host is named");
    const removed = await cli.run(["hosts", "remove", id!]);
    expect(removed.code, removed.stderr).toBe(0);
    expect(removed.stdout).toContain("revoked 1 key");
    expect((await owner.getConnectorHost(id!)).status).toBe(404);
  });

  it("tells a key that adding or relinking a host takes a person, and adds and relinks one on the private local command", async () => {
    const name = `Keyed ${fresh()}`;
    for (const args of [
      ["hosts", "add", name],
      ["hosts", "link", name],
    ]) {
      const refused = await cli.run(args);
      expect(refused.code, args.join(" ")).toBe(1);
      expect(refused.stderr).toContain("a person does it from an app");
      expect(refused.stderr).toContain("private local command");
      const json = await cli.refused(args);
      expect(json.envelope.error.server?.code).toBe("app_sign_in_required");
      if (args[1] === "add") {
        const hosts = await owner.listConnectorHosts();
        expect(hosts.data.data.map((host) => host.name)).not.toContain(name);
        const added = await onSocket.run(args);
        expect(added.code, added.stderr).toBe(0);
      }
    }
    const relinked = await onSocket.run(["hosts", "link", name]);
    expect(relinked.code, relinked.stderr).toBe(0);
    expect(relinked.stdout).toMatch(/\/connect#\S+/);
  });

  it("lists each host's name, whether it is linked, when it last looked and its connectors", async () => {
    await removeEveryHost();
    const idle = `Idle ${fresh()}`;
    expect((await onSocket.run(["hosts", "add", idle])).code).toBe(0);
    const busy = `Busy ${fresh()}`;
    const added = await onSocket.run(["--json", "hosts", "add", busy]);
    expect(added.code, added.stderr).toBe(0);
    const { link } = JSON.parse(added.stdout) as { link: string };
    const redeemed = await owner.redeemConnectorLink({
      code: link.split("#")[1],
    });
    expect(redeemed.status).toBe(201);
    const host = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: redeemed.data.key as string,
    });
    expect((await host.connectorHostSelf()).status).toBe(200);
    const plugin = `listed-${fresh()}`;
    const installed = await cli.run([
      "plugins",
      "install",
      bundleFile(plugin),
      "--host",
      busy,
    ]);
    expect(installed.code, installed.stderr).toBe(0);

    const [first, second] = (await owner.listConnectorHosts()).data.data;
    const table = await cli.run(["hosts", "list"]);
    expect(table.code, table.stderr).toBe(0);
    expect(
      table.stdout
        .trimEnd()
        .split("\n")
        .map((line) => line.split(/ {2,}/)),
    ).toEqual([
      ["id", "name", "linked", "last looked", "connectors"],
      [first!.id, idle, "no", "never", "none"],
      [second!.id, busy, "yes", second!.last_seen_at, plugin],
    ]);
    expect((await cli.run(["plugins", "remove", plugin])).code).toBe(0);
  });

  it("installs a plugin with a connector onto a host with --host, and names the one host it could use without it", async () => {
    await removeEveryHost();
    const only = `Only ${fresh()}`;
    expect((await onSocket.run(["hosts", "add", only])).code).toBe(0);
    const unassigned = `unassigned-${fresh()}`;
    const named = await cli.run(["plugins", "install", bundleFile(unassigned)]);
    expect(named.code, named.stderr).toBe(0);
    expect(named.stdout).toContain(`host ${only} could run it`);
    expect((await owner.getPlugin(unassigned)).data.connector_host).toBeNull();

    const second = `Second ${fresh()}`;
    expect((await onSocket.run(["hosts", "add", second])).code).toBe(0);
    const assigned = `assigned-${fresh()}`;
    const onto = await cli.run([
      "plugins",
      "install",
      bundleFile(assigned),
      "--host",
      second,
    ]);
    expect(onto.code, onto.stderr).toBe(0);
    expect(onto.stdout).toContain(`its connector runs on host ${second}`);
    const hosts = await owner.listConnectorHosts();
    const secondId = hosts.data.data.find((host) => host.name === second)?.id;
    expect((await owner.getPlugin(assigned)).data.connector_host).toBe(
      secondId,
    );
    const another = `another-${fresh()}`;
    const neither = await cli.run(["plugins", "install", bundleFile(another)]);
    expect(neither.code, neither.stderr).toBe(0);
    expect(neither.stdout).not.toContain("could run it");
    expect(neither.stdout).toContain("runs on no host yet");
  });

  it("assigns a connector to a host and to none, and says what removing its plugin stops and keeps", async () => {
    const host = `Assigning ${fresh()}`;
    expect((await onSocket.run(["hosts", "add", host])).code).toBe(0);
    const name = `moving-${fresh()}`;
    expect((await cli.run(["plugins", "install", bundleFile(name)])).code).toBe(
      0,
    );
    const onto = await cli.run(["plugins", "assign", name, "--host", host]);
    expect(onto.code, onto.stderr).toBe(0);
    expect(onto.stdout).toContain(`${name}'s connector runs on host ${host}`);
    const off = await cli.run(["plugins", "assign", name, "--none"]);
    expect(off.code, off.stderr).toBe(0);
    expect(off.stdout).toContain(`${name}'s connector runs on no host`);
    const neither = await cli.run(["plugins", "assign", name]);
    expect(neither.code).not.toBe(0);
    const removed = await cli.run(["plugins", "remove", name]);
    expect(removed.code, removed.stderr).toBe(0);
    expect(removed.stdout).toContain("its connector stopped");
    expect(removed.stdout).toContain(`source ${name} keeps`);
  });

  it("lists one row for each plugin, with its version, whether it has a connector and its host's name", async () => {
    await removeEveryHost();
    const studio = `Studio's $HOME ${fresh()}`;
    const lines = `Two\nlines ${fresh()}`;
    const first = await linkedHost(server, studio);
    await linkedHost(server, lines);
    const plain = `plain-${fresh()}`;
    const idle = `idle-${fresh()}`;
    const onStudio = `studio-${fresh()}`;
    const onLines = `lines-${fresh()}`;
    for (const args of [
      [bundleFile(plain, { connector: undefined })],
      [bundleFile(idle)],
    ]) {
      const made = await cli.run(["plugins", "install", ...args]);
      expect(made.code, made.stderr).toBe(0);
    }
    const proxy = await between();
    try {
      const through = cli.at(proxy.url);
      expect((await through.run(["plugins", "list"])).code).toBe(0);
      expect(proxy.sent).toEqual(["GET /plugins"]);
      for (const [name, host] of [
        [onStudio, studio],
        [onLines, lines],
      ] as const) {
        const made = await cli.run([
          "plugins",
          "install",
          bundleFile(name),
          "--host",
          host,
        ]);
        expect(made.code, made.stderr).toBe(0);
      }
      proxy.sent.length = 0;
      const listed = await through.run(["plugins", "list"]);
      expect(listed.code, listed.stderr).toBe(0);
      expect(proxy.sent).toEqual(["GET /plugins", "GET /connector-hosts"]);
      expect(listed.stdout).not.toContain('{"');
      const table = cells(listed.stdout);
      expect(table[0]).toEqual(["name", "version", "connector", "host"]);
      expect(table).toContainEqual([plain, "1.0.0", "no"]);
      expect(table).toContainEqual([idle, "1.0.0", "yes", "none"]);
      expect(table).toContainEqual([onStudio, "1.0.0", "yes", studio]);
      expect(table).toContainEqual([
        onLines,
        "1.0.0",
        "yes",
        lines.replace("\n", "\\u{a}"),
      ]);
    } finally {
      await proxy.stop();
    }

    const json = await cli.json<{
      data: { name: string; connector: unknown; connector_host: string }[];
    }>(["plugins", "list"]);
    const held = json.data.find((plugin) => plugin.name === onStudio);
    expect(held).toMatchObject({
      connector: { source: onStudio },
      connector_host: first.id,
    });

    const made = await new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    }).createKey({
      label: "cli connector hosts reader",
      source: `cli-connector-hosts-reader-${fresh()}`,
      permissions: [],
      type_permissions: { "*": "read" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const unable = await cli.as(made.data.key!).run(["plugins", "list"]);
    expect(unable.code, unable.stderr).toBe(0);
    expect(cells(unable.stdout)).toContainEqual([
      onStudio,
      "1.0.0",
      "yes",
      first.id,
    ]);
  });

  it("names a connector's host in its state, or says that none is assigned", async () => {
    const name = `Attic ${fresh()}`;
    const host = await linkedHost(server, name);
    const plugin = `stated-${fresh()}`;
    const installed = await cli.run([
      "plugins",
      "install",
      bundleFile(plugin),
      "--host",
      host.id,
    ]);
    expect(installed.code, installed.stderr).toBe(0);
    expect(installed.stdout).toContain(`its connector runs on host ${name}`);
    for (const command of ["status", "pause"]) {
      const said = await cli.run(["plugins", command, plugin]);
      expect(said.code, said.stderr).toBe(0);
      expect(said.stdout).toContain(`; host ${name};`);
      expect(said.stdout).not.toContain(host.id);
    }
    const state = await cli.json<{ host: string }>([
      "plugins",
      "status",
      plugin,
    ]);
    expect(state.host).toBe(host.id);

    const minted = await host.client.mintConnectorKey(plugin);
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const own = await cli
      .as(minted.data.key)
      .run(["plugins", "status", plugin]);
    expect(own.code, own.stderr).toBe(0);
    expect(own.stdout).toContain(`; host ${host.id};`);

    expect((await cli.run(["plugins", "assign", plugin, "--none"])).code).toBe(
      0,
    );
    const none = await cli.run(["plugins", "status", plugin]);
    expect(none.code, none.stderr).toBe(0);
    expect(none.stdout).toContain("; no host assigned;");
  });

  it("installs and updates nothing when --host names no single host", async () => {
    const twice = `Twin ${fresh()}`;
    const known = `Known ${fresh()}`;
    for (const name of [twice, twice, known]) {
      expect((await onSocket.run(["hosts", "add", name])).code).toBe(0);
    }
    const plugin = `checked-${fresh()}`;
    const refusals = async (file: string) => {
      for (const [host, said] of [
        ["no such host", "no connector host is named no such host"],
        [twice, `2 connector hosts are named ${twice}`],
        [
          "01a1fa31-0d2e-7c4a-9b51-3f2c8e6d1a07",
          "no connector host has the ID",
        ],
      ] as const) {
        const refused = await cli.refused([
          "plugins",
          "install",
          file,
          "--host",
          host,
        ]);
        expect(refused.code, host).toBe(1);
        expect(refused.envelope.error.code).toBe("invalid");
        expect(refused.envelope.error.message).toContain(said);
      }
    };
    const first = bundleFile(plugin);
    await refusals(first);
    expect((await owner.getPlugin(plugin)).status).toBe(404);
    const made = await cli.run(["plugins", "install", first, "--host", known]);
    expect(made.code, made.stderr).toBe(0);

    const later = bundleFile(plugin, { version: "1.1.0" });
    await refusals(later);
    expect((await owner.getPlugin(plugin)).data.version).toBe("1.0.0");
    const updated = await cli.run([
      "plugins",
      "install",
      later,
      "--host",
      known,
    ]);
    expect(updated.code, updated.stderr).toBe(0);
    expect((await owner.getPlugin(plugin)).data.version).toBe("1.1.0");
  });

  it("says the plugin is installed and how to finish when assigning it to --host fails", async () => {
    const spaced = `Back room's $HOME ${fresh()}`;
    const broken = `Broken\nname ${fresh()}`;
    const first = await linkedHost(server, spaced);
    const second = await linkedHost(server, broken);
    const proxy = await between(true);
    try {
      for (const [host, word] of [
        [spaced, `'${spaced.replace("'", "'\\''")}'`],
        [broken, second.id],
      ] as const) {
        const plugin = `halfway-${fresh()}`;
        const refused = await cli.refused([
          "--url",
          proxy.url,
          "--key",
          cli.key!,
          "plugins",
          "install",
          bundleFile(plugin),
          "--host",
          host,
        ]);
        expect(refused.code, refused.envelope.error.message).toBe(3);
        expect(refused.envelope.error.server?.status).toBe(503);
        const finish = `marfa --url ${proxy.url} plugins assign ${plugin} --host ${word}`;
        expect(refused.envelope.error.message).toContain(
          `installed ${plugin}, but`,
        );
        expect(refused.envelope.error.message).toContain(`\`${finish}\``);
        expect(refused.envelope.error.message).not.toContain(cli.key!);
        expect((await owner.getPlugin(plugin)).data.connector_host).toBeNull();

        // Run the printed words as a shell reads them, without the refusing way.
        const words = execFileSync("/bin/sh", [
          "-c",
          `printf '%s\\0' ${finish.slice("marfa ".length)}`,
        ])
          .toString()
          .split("\0")
          .slice(0, -1);
        const finished = await cli.run(words.slice(2));
        expect(finished.code, finished.stderr).toBe(0);
        expect((await owner.getPlugin(plugin)).data.connector_host).toBe(
          host === spaced ? first.id : second.id,
        );
      }
    } finally {
      await proxy.stop();
    }
  });
});
