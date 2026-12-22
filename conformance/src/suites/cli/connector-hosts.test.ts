import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { connectorBundle, fresh } from "../../utils/plugin-connector.js";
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

function bundleFile(name: string): string {
  const root = name.replaceAll("-", "");
  const file = join(
    tempFolder("marfa-connector-bundle-"),
    `${name}.plugin.json`,
  );
  writeFileSync(file, JSON.stringify(connectorBundle(name, root, name)));
  return file;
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
});
