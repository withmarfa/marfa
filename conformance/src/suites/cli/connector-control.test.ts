import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  connectorKey,
  fresh,
  hostMinted,
  installed,
  local,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own: plugins are the instance's.

let server: FreshServer;
let cli: Cli;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("cli-connector-control");
  const made = await local(server).createKey({
    label: "cli connector control",
    source: `cli-control-owner-${fresh()}`,
    permissions: ["schema.write", "connectors.manage"],
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
    metadata_permissions: { "*": "write" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  cli = new Cli(requireBinary(), server.apiUrl, made.data.key!);
  owner = new MarfaClient({ baseUrl: server.apiUrl, apiKey: made.data.key! });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

type State = {
  plugin: string;
  paused: boolean;
  run_requested_at: string | null;
  run_every_minutes: number;
  run_every_minutes_default: number;
  run_every_minutes_set: number | null;
};
type Preview = {
  id: string;
  status: string;
  result: unknown;
  mapping: Record<string, unknown> | null;
};

async function pendingOf(own: MarfaClient, name: string): Promise<Preview> {
  for (;;) {
    const listed = await own.listMappingPreviews(name, "pending");
    expect(listed.status, JSON.stringify(listed.error)).toBe(200);
    const first = listed.data.data[0] as Preview | undefined;
    if (first !== undefined) return first;
    await sleep(100);
  }
}

describe("a connector's pause, run and preview from the terminal", () => {
  it("shows the host sandbox status and warning when inspecting the plugin and its registration", async () => {
    const plugin = await installed(owner);
    const { client, host, id: key_id } = await hostMinted(server, plugin);
    const pluginStatus = ["plugins", "status", plugin.name];
    expect((await cli.run(pluginStatus)).stdout).toContain(
      "host sandbox: unreported",
    );
    const off = await host.reportConnectorSandbox(plugin.name, {
      key_id,
      mode: "off",
      start_sequence: 1,
    });
    expect(off.status).toBe(200);
    const paused = await cli.json<State>(["plugins", "pause", plugin.name]);
    expect(paused.paused).toBe(true);
    expect(off.data.warning).toBe(
      "At its last reported start, this connector ran without the operating-system sandbox. The host's usual limits still applied.",
    );
    expect((await cli.run(pluginStatus)).stdout).toContain(off.data.warning!);
    expect(await cli.json(pluginStatus)).toMatchObject({
      registration: null,
      host_sandbox: off.data,
    });
    const registered = await client.registerConnector({ name: plugin.name });
    expect(registered.status).toBe(201);
    const get = ["connectors", "get", registered.data.id];
    const list = ["connectors", "list"];
    for (const command of [get, list]) {
      const result = await cli.run(command);
      expect(result.code, result.stderr).toBe(0);
      expect(result.stdout).toContain(off.data.warning!);
    }
    expect(await cli.json(get)).toMatchObject({ host_sandbox: off.data });
    expect(await cli.json(list)).toMatchObject({
      data: expect.arrayContaining([
        expect.objectContaining({
          id: registered.data.id,
          host_sandbox: off.data,
        }),
      ]),
    });
    const on = await host.reportConnectorSandbox(plugin.name, {
      key_id,
      mode: "on",
      start_sequence: 2,
    });
    expect(on.status).toBe(200);
    for (const command of [pluginStatus, get, list]) {
      const result = await cli.run(command);
      expect(result.code, result.stderr).toBe(0);
      expect(result.stdout).toMatch(/\bon\b/);
      expect(result.stdout).not.toContain(off.data.warning!);
    }
  });

  it("pauses, resumes and runs a connector now, and shows what the owner chose", async () => {
    const plugin = await installed(owner);
    const asked = await cli.json<State>(["plugins", "run", plugin.name]);
    expect(asked.plugin).toBe(plugin.name);
    expect(asked.paused).toBe(false);
    expect(typeof asked.run_requested_at).toBe("string");
    expect(await cli.json<State>(["plugins", "status", plugin.name])).toEqual(
      asked,
    );

    const paused = await cli.json<State>(["plugins", "pause", plugin.name]);
    expect(paused).toMatchObject({ paused: true, run_requested_at: null });
    const refused = await cli.refused(["plugins", "run", plugin.name]);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.server?.code).toBe("connector_paused");

    const resumed = await cli.json<State>(["plugins", "resume", plugin.name]);
    expect(resumed.paused).toBe(false);
    expect((await owner.getConnectorControl(plugin.name)).data.paused).toBe(
      false,
    );
    const said = await cli.run(["plugins", "status", plugin.name]);
    expect(said.code, said.stderr).toBe(0);
    expect(said.stdout).toContain(plugin.name);
  });

  it("sets how often a connector runs, clears it back to the plugin's default, shows which is in force, and prints the server's refusal of a number out of range", async () => {
    const plugin = await installed(owner);
    const status = ["plugins", "status", plugin.name];
    const before = await cli.run(status);
    expect(before.code, before.stderr).toBe(0);
    expect(before.stdout).toContain(
      "runs every 15 minutes (the plugin's default)",
    );

    const set = await cli.json<State>([
      "plugins",
      "interval",
      plugin.name,
      "30",
    ]);
    expect(set).toMatchObject({
      run_every_minutes: 30,
      run_every_minutes_default: 15,
      run_every_minutes_set: 30,
    });
    const chosen = await cli.run(status);
    expect(chosen.stdout).toContain("runs every 30 minutes (your choice)");
    expect(await cli.json<State>(status)).toEqual(set);
    expect((await owner.getConnectorControl(plugin.name)).data).toMatchObject({
      run_every_minutes: 30,
      run_every_minutes_set: 30,
    });

    const refused = await cli.refused([
      "plugins",
      "interval",
      plugin.name,
      "4",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.server?.code).toBe("validation_error");
    expect(
      (await owner.getConnectorControl(plugin.name)).data.run_every_minutes,
    ).toBe(30);

    const cleared = await cli.json<State>([
      "plugins",
      "interval",
      plugin.name,
      "--default",
    ]);
    expect(cleared).toMatchObject({
      run_every_minutes: 15,
      run_every_minutes_set: null,
    });
    expect((await cli.run(status)).stdout).toContain(
      "runs every 15 minutes (the plugin's default)",
    );
  });

  it("asks for a mapping preview with a draft from a YAML file, and with --wait prints the connector's answer or refuses its failure", async () => {
    const plugin = await installed(owner);
    const { client: own } = await connectorKey(server, plugin);
    const draft = join(tempFolder("marfa-preview-draft-"), "draft.yaml");
    writeFileSync(draft, "tier: library\n");

    const asked = await cli.json<Preview>([
      "plugins",
      "mapping",
      "preview",
      plugin.name,
      "--kind",
      "issue",
      "--file",
      draft,
    ]);
    expect(asked.status).toBe("pending");
    expect(asked.mapping).toMatchObject({ tier: "library" });
    const first = await own.answerMappingPreview(plugin.name, asked.id, {
      error: "Cleared before the next.",
    });
    expect(first.status, JSON.stringify(first.error)).toBe(200);

    const rendered = {
      type: plugin.issue,
      properties: { title: "Rendered in the connector" },
    };
    const waiting = cli.json<Preview>([
      "plugins",
      "mapping",
      "preview",
      plugin.name,
      "--kind",
      "issue",
      "--wait",
    ]);
    const pending = await pendingOf(own, plugin.name);
    expect(pending.mapping).toBeNull();
    const answered = await own.answerMappingPreview(plugin.name, pending.id, {
      result: rendered,
    });
    expect(answered.status, JSON.stringify(answered.error)).toBe(200);
    const ready = await waiting;
    expect(ready).toMatchObject({
      id: pending.id,
      status: "ready",
      result: rendered,
    });

    const failing = cli.refused([
      "plugins",
      "mapping",
      "preview",
      plugin.name,
      "--kind",
      "comment",
      "--wait",
    ]);
    const next = await pendingOf(own, plugin.name);
    expect(
      (
        await own.answerMappingPreview(plugin.name, next.id, {
          error: "No comment to render.",
        })
      ).status,
    ).toBe(200);
    const failed = await failing;
    expect(failed.code).toBe(1);
    expect(failed.envelope.error.code).toBe("preview_ended");
    expect(failed.envelope.error.message).toContain("No comment to render.");
  });
});
