import { randomUUID } from "node:crypto";
import { existsSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { signInOwnerWithPassword } from "../../client/owner-session.js";
import { asDrawn } from "../../utils/approval-form.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { keepInKeychain, ownKeychain } from "../../utils/keychain.js";
import { jumpClock, MINUTE_MS } from "../../utils/moved-clock.js";
import {
  arriveAt,
  granted,
  runProvider,
  type Provider,
} from "../../utils/oauth-provider.js";
import { ON_MACOS } from "../../utils/platform.js";
import { linkedHost, type LinkedHost } from "../../utils/plugin-connector.js";
import { TEST_OWNER } from "../../utils/target.js";
import { pollUntil } from "../../utils/wait.js";
import { Mac } from "./apple-support.js";
import { Cli, once, requireBinary, type Outcome } from "./harness.js";
import {
  Computer as HostComputer,
  GENUINE,
  released,
  startMirror,
  type Mirror,
} from "./host-support.js";

// A server of its own: plugins and hosts are the instance's.
let server: FreshServer;
let provider: Provider;
let mirror: Mirror;
let owner: MarfaClient;
let key: string;

const TODOIST = ["plugins", "install", "todoist"];
const TOKEN = "a-token-nobody-prints";
const TOKEN_PROMPT = "Todoist API token";
const PLUGINS = [
  "todoist",
  "google-tasks",
  "apple-reminders",
  "apple-notes",
  "rss",
];
const REMINDERS = ["plugins", "install", "apple-reminders"];
const KEY_SETTING = "apple_bridge_key";

const target = () => ({
  apiUrl: server.apiUrl,
  controlSocket: server.controlSocket,
  key,
  mirror,
});

class Computer extends HostComputer {
  constructor() {
    super(target());
  }
}

interface Answered {
  outcome: string;
  connector_host: string | null;
  host: { id: string; name: string } | null;
  done: string[];
  missing: { step: string; setting: string | null; command: string }[];
  run: { outcome: string; error: string | null; arrived?: unknown } | null;
}

beforeAll(async () => {
  [server, provider, mirror] = await Promise.all([
    bootFreshServer("cli-plugins-first-run"),
    runProvider(),
    startMirror(),
  ]);
  await server.setFault(`sign-in-provider=${provider.origin}`);
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const made = await owner.createKey({
    label: "cli plugins first run",
    source: "cli-plugins-first-run-owner",
    permissions: ["schema.write", "connectors.manage"],
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  key = made.data.key!;
  mirror.files = { ...GENUINE, "plugins.json": released("plugins.json") };
  for (const name of PLUGINS)
    mirror.files[`${name}.plugin.json`] = released(`${name}.plugin.json`);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  mirror?.listening.close();
  await Promise.all([server?.stop(), provider?.close()]);
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  for (const name of PLUGINS) await owner.removePlugin(name);
  for (const { id } of await hosts()) await owner.removeConnectorHost(id);
});

async function hosts(): Promise<{ id: string; name: string }[]> {
  return (await owner.listConnectorHosts()).data.data as {
    id: string;
    name: string;
  }[];
}

/** A host that runs: Marfa has just heard from it. */
async function runningHost(name: string): Promise<LinkedHost> {
  const host = await linkedHost(server, name);
  expect((await host.client.connectorHostSelf()).status).toBe(200);
  return host;
}

/** Runs the connector once as its host does when its owner asks: it brings `items`, then reports. */
async function runWhenAsked(
  host: MarfaClient,
  plugin: string,
  signal: AbortSignal,
  items: { type: string; properties: Record<string, unknown> }[],
  error?: string,
  underWay = false,
): Promise<void> {
  const asked = await pollUntil(
    `a run of ${plugin} to be asked for`,
    async () => {
      const control = await owner.getConnectorControl(plugin);
      if (control.status !== 200) return undefined;
      const { host, run_requested_at } = control.data as {
        host: string | null;
        run_requested_at: string | null;
      };
      return host === null ? undefined : (run_requested_at ?? undefined);
    },
    signal,
  );
  const { client: connector } = await startedOn(host, plugin);
  for (const item of items) {
    const made = await connector.createItem(item);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
  }
  const now = new Date().toISOString();
  if (underWay) {
    const earlier = await connector.reportConnectorRun({
      outcome: "failed",
      started_at: now,
      finished_at: now,
      error: "The old token",
    });
    expect(earlier.status, JSON.stringify(earlier.error)).toBe(201);
    // Past one look of the command, which looks every two seconds and sends nothing that says it has.
    await sleep(2_500);
  }
  const reported = await connector.reportConnectorRun({
    outcome: error === undefined ? "succeeded" : "failed",
    started_at: now,
    finished_at: now,
    run_requested_at: asked,
    ...(error === undefined ? {} : { error }),
  });
  expect(reported.status, JSON.stringify(reported.error)).toBe(201);
}

/** A connector's own client, registered as its host starts it. */
async function startedOn(
  host: MarfaClient,
  plugin: string,
): Promise<{ client: MarfaClient; id: string }> {
  const minted = await host.mintConnectorKey(plugin);
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  const client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: minted.data.key,
  });
  const registered = await client.registerConnector({ name: plugin });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  return { client, id: registered.data.id };
}

async function saveTarget(
  plugin: string,
  targets: Record<string, string>,
): Promise<void> {
  const { version, kinds } = (await owner.getConnectorMapping(plugin)).data;
  const saved = await owner.saveConnectorMapping(plugin, {
    version,
    kinds: Object.fromEntries(
      Object.entries(kinds).map(([kind, held]) => [
        kind,
        targets[kind] === undefined
          ? held
          : { enabled: true, target_type: targets[kind] },
      ]),
    ),
  });
  expect(saved.status, JSON.stringify(saved.error)).toBe(200);
}

async function signInTo(plugin: string): Promise<void> {
  const started = await owner.startConnectorSignIn(plugin);
  expect(started.status, JSON.stringify(started.error)).toBe(201);
  const state = new URL(started.data.url as string).searchParams.get("state");
  await arriveAt(server.apiUrl, { state: state!, code: "c" });
}

const task = (title: string) => ({
  type: "todoist.task",
  properties: { title },
});

describe("a new plugin's first run", () => {
  it("asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on", async (context) => {
    const studio = await runningHost("Studio");
    const here = new Computer();
    const [ran] = await Promise.all([
      here.withKey().runAtTerminal(TODOIST, TOKEN, { prompt: TOKEN_PROMPT }),
      runWhenAsked(studio.client, "todoist", context.signal, [
        task("Water the plants"),
        task("Call the vet"),
      ]),
    ]);
    expect(ran.code, ran.stdout).toBe(0);
    expect(ran.stdout).toContain("first run on Studio");
    expect(ran.stdout).toContain("2 tasks arrived");
    expect(ran.stdout).not.toContain(TOKEN);
    expect((await owner.getPlugin("todoist")).data.connector_host).toBe(
      studio.id,
    );

    await owner.controlConnector("todoist", "pause");
    await owner.assignConnector("todoist", null);
    await owner.setConnectorSettings("todoist", { todoist_api_token: null });
    const updated = await here.withKey().runAtTerminal(TODOIST, "");
    expect(updated.code, updated.stdout).toBe(0);
    expect(updated.stdout).toContain("is already installed");
    expect((await owner.getConnectorControl("todoist")).data).toMatchObject({
      paused: true,
      host: null,
    });
  });

  it("asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done", async (context) => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    const said = await cli.run(TODOIST);
    expect(said.code, said.stderr).toBe(6);
    expect(said.stdout).toContain(TOKEN_PROMPT);
    expect(said.stdout).toContain(
      "\n  marfa plugins secret todoist todoist_api_token\n",
    );
    const json = await cli.run(["--json", ...TODOIST]);
    expect(json.code, json.stderr).toBe(6);
    expect(JSON.parse(json.stdout)).toMatchObject({
      outcome: "unchanged",
      connector_host: null,
      host: { id: studio.id, name: "Studio" },
      done: [],
      missing: [
        {
          step: "setting",
          setting: "todoist_api_token",
          command: "marfa plugins secret todoist todoist_api_token",
        },
      ],
      run: null,
    });
    expect((await owner.getPlugin("todoist")).data.connector_host).toBeNull();

    const command = ["plugins", "secret", "todoist", "todoist_api_token"];
    expect((await cli.run(command, { stdin: TOKEN })).code).toBe(0);
    const [ended] = await Promise.all([
      cli.run(["--json", ...TODOIST]),
      runWhenAsked(studio.client, "todoist", context.signal, [task("Sweep")]),
    ]);
    expect(ended.code, ended.stderr).toBe(0);
    const answer = JSON.parse(ended.stdout) as Answered;
    expect(answer).toMatchObject({
      connector_host: studio.id,
      done: ["assignment", "run"],
      missing: [],
      run: { outcome: "succeeded", arrived: { task: 1 } },
    });
    expect(ended.stdout + ended.stderr).not.toContain(TOKEN);
  });

  it("shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again", async (context) => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    const install = ["plugins", "install", "google-tasks"];
    const arrive = (query: Record<string, string>) => {
      let seen = false;
      return (text: string) => {
        const state = /[?&]state=([^&\s]+)[^\n]*\n/.exec(text)?.[1];
        if (seen || state === undefined) return;
        seen = true;
        void arriveAt(server.apiUrl, { state, ...query });
      };
    };
    const refused = await cli.runAtTerminal(install, "an-id.apps", {
      prompt: "Google client ID:",
      then: [
        ["Google client secret", " padded "],
        [
          "white space at either end. Try again.\r\nGoogle client secret",
          "a-client-secret",
        ],
      ],
      onText: arrive({ error: "access_denied" }),
    });
    expect(refused.code, refused.stdout).toBe(1);
    expect(refused.stdout).toContain("an-id.apps");
    expect(refused.stdout).not.toContain("a-client-secret");
    expect(refused.stdout).toContain(
      "To go on from there, run: marfa plugins install google-tasks",
    );

    const [ran] = await Promise.all([
      cli.runAtTerminal(install, "", { onText: arrive({ code: "c" }) }),
      runWhenAsked(studio.client, "google-tasks", context.signal, [
        { type: "google.tasks.list", properties: { title: "Home" } },
        { type: "google.tasks.task", properties: { title: "Dust" } },
        { type: "google.tasks.task", properties: { title: "Mop" } },
      ]),
    ]);
    expect(ran.code, ran.stdout).toBe(0);
    expect(ran.stdout).not.toContain("Google client");
    expect(ran.stdout).toContain("2 tasks and 1 list arrived");
  });

  it("says how to choose between several hosts and changes nothing, and takes the one --host names", async () => {
    await runningHost("Studio");
    const attic = await runningHost("The attic");
    const cli = new Computer().withKey();
    const refused = await cli.refused(TODOIST);
    expect(refused.code).toBe(2);
    expect(refused.envelope.error.code).toBe("usage");
    const { message } = refused.envelope.error;
    expect(message).toContain("marfa plugins install todoist --host Studio");
    expect(message).toContain(
      "marfa plugins install todoist --host 'The attic'",
    );
    expect((await owner.getPlugin("todoist")).status).toBe(404);

    const chosen = await cli.run(["--json", ...TODOIST, "--host", "The attic"]);
    expect(chosen.code, chosen.stderr).toBe(6);
    expect((JSON.parse(chosen.stdout) as Answered).host?.id).toBe(attic.id);
  });

  it("makes this computer the host where there is none, one host for two runs at once and after a killed one, and uses it from then on", async (context) => {
    const here = new Computer();
    here.write("hold");
    const killed = here.onSocket().hold(TODOIST);
    await pollUntil(
      "the installer to run",
      () => (here.has("holding") ? true : undefined),
      context.signal,
    );
    killed.kill("SIGKILL");
    await once(killed, "close");
    const [left] = await hosts();
    expect(left).toBeDefined();
    // The installer the killed command left would link the host: its link is ended first.
    await owner.linkConnectorHost(left!.id);
    rmSync(join(here.home, "hold"));

    const both = await Promise.all([
      here.onSocket().run(["--json", ...TODOIST]),
      here.onSocket().run(["--json", ...TODOIST]),
    ]);
    const codes = both.map((ran) => ran.code).sort();
    expect(
      [
        [1, 6],
        [6, 6],
      ],
      both[0].stderr + both[1].stderr,
    ).toContainEqual(codes);
    const [made, ...others] = await hosts();
    expect(others).toEqual([]);
    expect(made!.id).not.toBe(left!.id);
    const again = await here.onSocket().run(["--json", ...TODOIST]);
    expect(again.code, again.stderr).toBe(6);
    expect((JSON.parse(again.stdout) as Answered).host?.id).toBe(made!.id);

    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    const host = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: here.read("host/host.key").trim(),
    });
    const [ran] = await Promise.all([
      here.onSocket().run(TODOIST),
      runWhenAsked(host, "todoist", context.signal, []),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    expect(ran.stdout).toContain("The first run ended well");
    expect(await hosts()).toHaveLength(1);
  });

  it("gives a key the command its owner runs to make the host, and says that the plugin syncs while this computer is awake unless Marfa runs here", async () => {
    const here = new Computer();
    const same = await here.withKey().run(TODOIST);
    expect(same.code, same.stderr).toBe(6);
    expect(same.stdout).toContain("hosts install");
    expect(same.stderr).toContain("No computer runs plugins");
    expect(same.stderr).not.toContain("awake");
    // The same server by an address that isn't read as this computer's.
    const other = server.apiUrl.replace(/\/\/[^:/]+/, "//[::ffff:127.0.0.1]");
    const away = await here
      .withKey()
      .at(other)
      .run(["--json", ...TODOIST]);
    expect(away.code, away.stderr).toBe(6);
    expect((JSON.parse(away.stdout) as Answered).missing).toMatchObject([
      { step: "setting" },
      { step: "host", command: expect.stringContaining("hosts install") },
    ]);
    const said = await here.withKey().at(other).run(TODOIST);
    expect(said.stderr).toContain("syncs only while it's awake");
    const typed = await here
      .withKey()
      .runAtTerminal(TODOIST, TOKEN, { prompt: TOKEN_PROMPT });
    expect(typed.code, typed.stdout).toBe(6);
    expect(typed.stdout).toContain("hosts install");
    expect(typed.stdout).not.toContain("Nothing was changed");
    expect(await hosts()).toHaveLength(0);
  });

  it("keeps what was done when Ctrl-C ends it, and says the command that goes on", async () => {
    await runningHost("Studio");
    const cli = new Computer().withKey();
    const stopped = await cli.runAtTerminal(
      ["plugins", "install", "google-tasks"],
      "an-id.apps",
      {
        prompt: "Google client ID:",
        then: [["Google client secret", "\u0003"]],
      },
    );
    expect(stopped.code, stopped.stdout).not.toBe(0);
    expect(stopped.stdout).toContain(
      "To go on from there, run: marfa plugins install google-tasks",
    );
    const left = await cli.run([
      "--json",
      "plugins",
      "install",
      "google-tasks",
    ]);
    expect(JSON.parse(left.stdout)).toMatchObject({
      outcome: "unchanged",
      missing: [
        { step: "setting", setting: "google_client_secret" },
        { step: "sign_in" },
      ],
    });
  });

  it("fails with the run's own error, and waits for a new run once the token is changed", async (context) => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    const [installed] = await Promise.all([
      cli.runAtTerminal(TODOIST, "old", { prompt: TOKEN_PROMPT }),
      runWhenAsked(
        studio.client,
        "todoist",
        context.signal,
        [],
        "Todoist refused the token (HTTP 401)",
      ),
    ]);
    expect(installed.code, installed.stdout).toBe(1);
    expect(installed.stdout).toContain("Todoist refused the token (HTTP 401)");
    expect(installed.stdout).toContain(
      "marfa plugins secret todoist todoist_api_token",
    );

    const [failed] = await Promise.all([
      cli.run(["--json", ...TODOIST]),
      runWhenAsked(studio.client, "todoist", context.signal, [], "Still no"),
    ]);
    expect(failed.code).toBe(1);
    expect((JSON.parse(failed.stdout) as Answered).run).toMatchObject({
      outcome: "failed",
      error: "Still no",
    });
    const envelope = JSON.parse(failed.stderr.trim().split("\n").at(-1)!) as {
      error: { code: string };
    };
    expect(envelope.error.code).toBe("first_run_failed");

    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    const [ran] = await Promise.all([
      cli.run(TODOIST),
      runWhenAsked(
        studio.client,
        "todoist",
        context.signal,
        [task("Iron")],
        undefined,
        true,
      ),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    expect(ran.stdout).toContain("1 task arrived");
  });

  it("says when Marfa last heard from a host that is silent, which host no computer has, and that a long run goes on by itself", async () => {
    const cli = new Computer().withKey();
    const unlinked = (await owner.createConnectorHost("Cellar")).data.host as {
      id: string;
    };
    await cli.run(TODOIST);
    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    const never = await cli.run(TODOIST);
    expect(never.code, never.stderr).toBe(6);
    expect(never.stdout).toContain("marfa hosts link Cellar");

    await owner.assignConnector("todoist", null);
    await owner.removeConnectorHost(unlinked.id);
    await jumpClock(server, -10 * MINUTE_MS);
    const studio = await runningHost("Studio");
    await jumpClock(server, 10 * MINUTE_MS);
    const seen = (await owner.getConnectorHost(studio.id)).data.last_seen_at;
    const silent = await cli.run(TODOIST);
    expect(silent.code, silent.stderr).toBe(6);
    expect(silent.stdout).toContain(`last heard from at ${String(seen)}`);

    expect((await studio.client.connectorHostSelf()).status).toBe(200);
    const long = await cli
      .withEnv({ MARFA_TEST_FIRST_RUN_MS: "500" })
      .run(TODOIST);
    expect(long.code, long.stderr).toBe(0);
    expect(long.stdout).toContain("It goes on by itself");
    expect(long.stdout).toContain("marfa connectors list");
  });

  it("leaves a paused connector paused, and names the command that resumes it", async () => {
    await runningHost("Studio");
    const cli = new Computer().withKey();
    await cli.run(TODOIST);
    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    await owner.controlConnector("todoist", "pause");
    const ran = await cli.run(["--json", ...TODOIST]);
    expect(ran.code, ran.stderr).toBe(6);
    expect((JSON.parse(ran.stdout) as Answered).missing).toMatchObject([
      { step: "resume", command: "marfa plugins resume todoist" },
    ]);
    expect((await owner.getConnectorControl("todoist")).data.paused).toBe(true);
  });

  it("does nothing but install with --no-setup, an Apple plugin too", async () => {
    await runningHost("Studio");
    const mac = new Mac(target());
    for (const plugin of ["todoist", "apple-reminders"]) {
      const install = ["plugins", "install", plugin, "--no-setup"];
      const bare = await mac.withKey().runAtTerminal(install, "");
      expect(bare.code, bare.stdout).toBe(0);
      expect(bare.stdout).not.toContain(TOKEN_PROMPT);
      expect((await owner.getPlugin(plugin)).data.connector_host).toBeNull();
    }
    expect(mac.made).toEqual([]);
  });

  it("takes a pasted list whole at a hidden prompt, a blank line in it too, and leaves the shell nothing to run", async (context) => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    const feeds = ["one", "two"].map(
      (name) => `https://${name}.example/feed?token=${randomUUID()}`,
    );
    for (const how of ["pasted", "pasted unmarked"] as const) {
      await owner.removePlugin("rss");
      const [ran] = await Promise.all([
        cli.runInShell(
          ["plugins", "install", "rss"],
          [
            ["Feeds, one on each line", `${feeds.join("\n\n")}\n`, how],
            ["", ""],
          ],
        ),
        runWhenAsked(studio.client, "rss", context.signal, []),
      ]);
      expect(ran.code, ran.stdout).toBe(0);
      for (const feed of feeds) expect(ran.stdout).not.toContain(feed);
      expect(ran.stdout).toContain(
        "What you type isn't shown. To finish, press Return on an empty line.",
      );
      const { client, id } = await startedOn(studio.client, "rss");
      const own = (await client.readOwnConnectorSettings(id)).data as {
        settings: { name: string; value: unknown }[];
      };
      expect(
        own.settings.find(({ name }) => name === "rss_feeds")?.value,
        how,
      ).toBe(feeds.join("\n\n"));
    }
  });

  it("says before it asks where to get what a plugin needs, and only where it asks", async () => {
    await runningHost("Studio");
    const cli = new Computer().withKey();
    const where = "https://docs.marfa.so/catalog/connectors/todoist";
    const asked = await cli.runAtTerminal(TODOIST, "\u0003", {
      prompt: TOKEN_PROMPT,
    });
    expect(asked.stdout.split(where)).toHaveLength(2);
    expect(asked.stdout.indexOf(where)).toBeLessThan(
      asked.stdout.indexOf(TOKEN_PROMPT),
    );
    expect(asked.stdout).toContain(
      `${TOKEN_PROMPT} (what you type isn't shown):`,
    );
    const told = await cli.run(TODOIST);
    expect(told.code, told.stderr).toBe(6);
    expect(told.stdout + told.stderr).not.toContain(where);
  });

  it("finds out before it asks that this computer can't be the host, and lists the command that makes it one", async () => {
    const bare = new Computer();
    bare.tool("launchctl", "exit 112");
    bare.tool("systemctl", "exit 1");
    const needs = async (cli: Cli, flag: string) => {
      const listed = await cli.run(["--json", ...TODOIST]);
      expect(listed.code, listed.stderr).toBe(6);
      const { missing } = JSON.parse(listed.stdout) as Answered;
      expect(missing).toMatchObject([
        { step: "setting", setting: "todoist_api_token" },
        {
          step: "host",
          command: `marfa --socket ${server.controlSocket} hosts install ${flag}`,
        },
      ]);
      expect(listed.stdout).not.toContain("this command again with");
      expect(listed.stdout + listed.stderr).not.toContain(
        "Nothing was changed",
      );
    };
    await needs(bare.onSocket(), "--no-service");
    const typed = await bare
      .onSocket()
      .runAtTerminal(TODOIST, TOKEN, { prompt: TOKEN_PROMPT });
    expect(typed.code, typed.stdout).toBe(6);
    const said = typed.stdout.indexOf("This computer can't run Todoist yet");
    expect(said).toBeGreaterThan(-1);
    expect(said).toBeLessThan(typed.stdout.indexOf(TOKEN_PROMPT));
    expect(typed.stdout).toContain("hosts install --no-service");
    const silent = await bare.onSocket().runAtTerminal(TODOIST, "");
    expect(silent.code, silent.stdout).toBe(6);
    expect(silent.stdout).not.toContain("This computer can't run Todoist yet");
    expect(await hosts()).toEqual([]);

    await owner.setConnectorSettings("todoist", { todoist_api_token: null });
    const linked = new Computer();
    await linked.onSocket().json(["hosts", "install", "Studio"]);
    await owner.removeConnectorHost((await hosts())[0]!.id);
    await needs(linked.onSocket(), "--replace");
    // The installer alone finds a link whose program is gone.
    rmSync(join(linked.home, ".local"), { recursive: true });
    await needs(linked.onSocket(), "--replace");
    expect(await hosts()).toEqual([]);
    await linked.onSocket().json(["hosts", "install", "Studio", "--replace"]);
    const ready = await linked.onSocket().run(["--json", ...TODOIST]);
    expect((JSON.parse(ready.stdout) as Answered).missing).toHaveLength(1);
  });

  it("looks the host up before it installs anything, for an Apple plugin too", async () => {
    await runningHost("Studio");
    const cli = new Computer().withKey();
    for (const plugin of ["apple-reminders", "todoist"]) {
      const refused = await cli.refused([
        "plugins",
        "install",
        plugin,
        "--host",
        "Nowhere",
      ]);
      expect(refused.code, plugin).toBe(1);
      expect(refused.envelope.error.message).toContain("Nowhere");
      expect((await owner.getPlugin(plugin)).status, plugin).toBe(404);
    }
  });

  it("only updates a plugin that has run a hundred times, though every run Marfa still lists failed", async () => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    await cli.run(TODOIST);
    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    await owner.assignConnector("todoist", studio.id);
    const { client } = await startedOn(studio.client, "todoist");
    const now = new Date().toISOString();
    const report = async (error?: string) => {
      const reported = await client.reportConnectorRun({
        outcome: error === undefined ? "succeeded" : "failed",
        started_at: now,
        finished_at: now,
        ...(error === undefined ? {} : { error }),
      });
      expect(reported.status, JSON.stringify(reported.error)).toBe(201);
    };
    await report();
    for (let run = 0; run < 100; run += 1) await report("The service is down");
    await owner.assignConnector("todoist", null);
    await owner.controlConnector("todoist", "pause");

    const updated = await cli.run(TODOIST);
    expect(updated.code, updated.stdout + updated.stderr).toBe(0);
    expect(updated.stdout).toContain("is already installed");
    expect((await owner.getConnectorControl("todoist")).data).toMatchObject({
      paused: true,
      host: null,
      run_requested_at: null,
    });
  });

  it("counts what arrived as the type the owner mapped each kind onto, and gives the run's words where two kinds share one", async (context) => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    await cli.run(TODOIST);
    await owner.setConnectorSettings("todoist", { todoist_api_token: TOKEN });
    await saveTarget("todoist", { task: "core.task" });
    const mapped = (title: string) => ({
      type: "core.task",
      properties: { title },
    });
    const [ran] = await Promise.all([
      cli.run(TODOIST),
      runWhenAsked(studio.client, "todoist", context.signal, [
        mapped("Prune"),
        mapped("Rake"),
      ]),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    expect(ran.stdout).toContain("2 tasks arrived");

    const google = ["--json", "plugins", "install", "google-tasks"];
    await cli.run(google);
    await owner.setConnectorSettings("google-tasks", {
      google_client_id: "an-id.apps",
      google_client_secret: "a-client-secret",
    });
    await signInTo("google-tasks");
    await saveTarget("google-tasks", { list: "core.task", task: "core.task" });
    const [shared] = await Promise.all([
      cli.run(google),
      runWhenAsked(studio.client, "google-tasks", context.signal, [
        mapped("Weed"),
      ]),
    ]);
    expect(shared.code, shared.stderr).toBe(0);
    expect((JSON.parse(shared.stdout) as Answered).run).toMatchObject({
      outcome: "succeeded",
      arrived: null,
    });
  });

  it("needs a new sign-in where the service refused the one it has, and assigns no host before it", async () => {
    const studio = await runningHost("Studio");
    const cli = new Computer().withKey();
    const install = ["--json", "plugins", "install", "google-tasks"];
    await cli.run(install);
    await owner.setConnectorSettings("google-tasks", {
      google_client_id: "an-id.apps",
      google_client_secret: "a-client-secret",
    });
    await signInTo("google-tasks");
    await owner.assignConnector("google-tasks", studio.id);
    const { client, id } = await startedOn(studio.client, "google-tasks");
    provider.answer = () => ({ status: 400, body: { error: "invalid_grant" } });
    try {
      expect((await client.getConnectorAccessToken(id)).status).toBe(409);
    } finally {
      provider.answer = granted;
    }
    await owner.assignConnector("google-tasks", null);

    const refused = await cli.run(install);
    expect(refused.code, refused.stderr).toBe(6);
    expect((JSON.parse(refused.stdout) as Answered).missing).toMatchObject([
      {
        step: "sign_in",
        command: "marfa plugins sign-in google-tasks --wait",
      },
    ]);
    expect(
      (await owner.getPlugin("google-tasks")).data.connector_host,
    ).toBeNull();
    const asked = await cli.runAtTerminal(install.slice(1), "\u0003", {
      prompt: "state=",
    });
    expect(asked.stdout).toContain("Open this address in a browser to sign in");
  });

  it("installs nothing for a key that cannot manage connectors", async () => {
    await runningHost("Studio");
    const made = await owner.createKey({
      label: "cli plugins first run reader",
      source: "cli-plugins-first-run-reader",
      permissions: ["schema.write"],
      type_permissions: { "*": "write" },
      edge_permissions: { "*": "write" },
    });
    const refused = await new Computer()
      .withKey()
      .as(made.data.key!)
      .refused(TODOIST);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.server?.code).toBe("forbidden");
    expect((await owner.getPlugin("todoist")).status).toBe(404);
  });
});

describe("a plugin that reads a Mac's own apps", () => {
  const needed = (ran: Outcome) =>
    (JSON.parse(ran.stdout) as Answered).missing.map(({ step, command }) => [
      step,
      command,
    ]);
  const allow = (permission: string) => [
    "permission",
    expect.stringMatching(new RegExp(`apple-bridge' allow ${permission}$`)),
  ];

  /** This Mac's own host, once the command has set it up. */
  const hostOf = (mac: Mac) =>
    new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: mac.read("host/host.key").trim(),
    });

  const keyInMarfa = async (mac: Mac, plugin: string) => {
    const { client, id } = await startedOn(hostOf(mac), plugin);
    const own = (await client.readOwnConnectorSettings(id)).data as {
      settings: { name: string; value: unknown }[];
    };
    return own.settings.find(({ name }) => name === KEY_SETTING)?.value;
  };

  /** Ends the first run as the connector does, once the host is there to run it. */
  const firstRun = async (
    mac: Mac,
    plugin: string,
    signal: AbortSignal,
    error?: string,
  ) => {
    await pollUntil(
      "the host to be linked",
      () => (mac.has("host/host.key") ? true : undefined),
      signal,
    );
    await runWhenAsked(hostOf(mac), plugin, signal, [], error);
  };

  it("goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice", async (context) => {
    await runningHost("Studio");
    await runningHost("The attic");
    const mac = new Mac(target());
    const cli = mac.onSocket();
    const grantFullDisk = (text: string) => {
      if (text.includes("In System Settings, choose Full Disk Access."))
        mac.grant("full-disk-access");
    };
    const stopped = await cli.runAtTerminal(REMINDERS, "\u0003", {
      prompt: "asks for reminders",
      onText: grantFullDisk,
    });
    expect(stopped.code, stopped.stdout).not.toBe(0);
    expect(stopped.stdout).toContain(
      `To go on from there, run: marfa --socket ${server.controlSocket} plugins install apple-reminders`,
    );
    for (const said of [
      "To read Reminders, Apple Reminders needs the permission Full Disk Access.",
      "Drag Marfa Apple Bridge into the list from the Finder window that opens, or turn it on if it's in the list already. Confirm with this Mac's password or Touch ID.",
      "Full Disk Access is allowed.",
      "To make changes in Reminders, Apple Reminders needs the permission Reminders. To let Apple Reminders only read, press Return.",
    ])
      expect(stopped.stdout).toContain(said);
    const toThere = [
      "host bridge install --json",
      "service on",
      "allow full-disk-access",
      "allow reminders",
    ];
    expect(mac.log).toEqual(toThere);

    mac.write("answers/reminders", "granted");
    // A permission that was just given makes the bridge start again, and it takes no request until it has.
    mac.write("starts again");
    const [ran] = await Promise.all([
      cli.runAtTerminal(REMINDERS, ""),
      firstRun(mac, "apple-reminders", context.signal),
    ]);
    expect(ran.code, ran.stdout).toBe(0);
    expect(ran.stdout).not.toContain("Full Disk Access");
    expect(ran.stdout).toContain("Apple Reminders now syncs by itself");
    expect(mac.log).toEqual([
      ...toThere,
      "allow reminders",
      "allow reminders",
      "approve apple-reminders",
    ]);
    const made = (await hosts()).filter(
      ({ name }) => !["Studio", "The attic"].includes(name),
    );
    expect(made).toHaveLength(1);
    expect((await owner.getPlugin("apple-reminders")).data.connector_host).toBe(
      made[0]!.id,
    );
    expect(mac.keys).toHaveLength(1);
    expect(await keyInMarfa(mac, "apple-reminders")).toBe(mac.keys[0]);
    expect(stopped.stdout + ran.stdout).not.toContain(mac.keys[0]);
  });

  it("raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own", async (context) => {
    const mac = new Mac(target());
    const cli = mac.onSocket();
    const listed = await cli.run(["--json", ...REMINDERS]);
    expect(listed.code, listed.stderr).toBe(6);
    expect(needed(listed)).toEqual([
      allow("full-disk-access"),
      allow("reminders"),
    ]);
    expect(JSON.parse(listed.stdout)).toMatchObject({
      connector_host: null,
      done: ["host", "plugin", "bridge", "approval"],
      missing: [{ setting: null }, { setting: null }],
    });
    const done = [
      "host bridge install --json",
      "service on",
      "approve apple-reminders",
    ];
    expect(mac.log).toEqual(done);
    expect(listed.stdout + listed.stderr).not.toContain(mac.keys[0]);

    mac.grant("full-disk-access");
    const less = await cli.run(["--json", ...REMINDERS]);
    expect(less.code, less.stderr).toBe(6);
    expect(needed(less)).toEqual([allow("reminders")]);
    mac.grant("reminders");
    const [ran] = await Promise.all([
      cli.run(["--json", ...REMINDERS]),
      firstRun(mac, "apple-reminders", context.signal),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    expect((JSON.parse(ran.stdout) as Answered).done).toEqual([
      "assignment",
      "run",
    ]);
    expect(mac.log).toEqual(done);

    const second = await cli.run([
      "--json",
      "plugins",
      "install",
      "apple-notes",
    ]);
    expect(second.code, second.stderr).toBe(6);
    expect(needed(second)).toEqual([allow("notes-shortcut"), allow("notes")]);
    expect(mac.log).toEqual([...done, "approve apple-notes"]);
  });

  it("says how to turn on a permission that was denied, goes on without one for changes when Return is pressed, and lists one nobody answers", async (context) => {
    const mac = new Mac(target());
    const unanswered = await mac
      .onSocket()
      .withEnv({ MARFA_TEST_PERMISSION_WAIT_MS: "1500" })
      .runAtTerminal(REMINDERS, "", {
        prompt: "In System Settings, choose Full Disk Access.",
      });
    expect(unanswered.code, unanswered.stdout).toBe(6);
    expect(unanswered.stdout).toContain("can't read Reminders without it");
    expect(unanswered.stdout).toMatch(
      /add Marfa Apple Bridge to Full Disk Access and turn it on:\s+\S.*apple-bridge' allow full-disk-access/,
    );
    expect(unanswered.stdout).toMatch(/apple-bridge' allow reminders/);
    expect(mac.log).not.toContain("allow reminders");

    mac.grant("full-disk-access");
    mac.write("answers/reminders", "denied");
    const [ran] = await Promise.all([
      mac.onSocket().runAtTerminal(REMINDERS, "", {
        prompt: "Turn it on in System Settings > Privacy & Security",
      }),
      firstRun(mac, "apple-reminders", context.signal),
    ]);
    expect(ran.code, ran.stdout).toBe(0);
    expect(ran.stdout).toMatch(
      /Apple Reminders only reads Reminders for now\. To allow changes later, run: open \S+reminders/,
    );
    expect(ran.stdout).toContain("now syncs by itself");
  });

  it("goes on waiting once the bridge stops waiting for an answer, and then goes by what the person did since", async (context) => {
    const mac = new Mac(target());
    mac.grant("full-disk-access");
    mac.write("waits a second");
    const [ran] = await Promise.all([
      mac.onSocket().runAtTerminal(REMINDERS, "\u0004", {
        prompt: "Turn it on in System Settings > Privacy & Security",
      }),
      pollUntil(
        "the bridge to stop waiting",
        () => mac.log.includes("gave up reminders") || undefined,
        context.signal,
      ).then(() => mac.write("permissions/reminders", "denied")),
    ]);
    expect(ran.code, ran.stdout).toBe(6);
    expect(ran.stdout).not.toContain("couldn't ask");
    expect(mac.log.filter((done) => done === "allow reminders")).toHaveLength(
      1,
    );
    const listed = ran.stdout.slice(ran.stdout.indexOf("It still needs"));
    expect(listed).toMatch(/open '?x-apple\.systempreferences:\S*reminders/);
    expect(listed).not.toContain("apple-bridge' allow");
  });

  it("changes nothing where another host has the plugin and no run has succeeded, where --host names another, and on a computer that can't run the bridge", async () => {
    const studio = await runningHost("Studio");
    const mac = new Mac(target());
    const refused = async (cli: Cli, args: string[], code: string) => {
      const said = await cli.refused(args);
      expect(said.envelope.error.code, said.envelope.error.message).toBe(code);
      expect(said.envelope.error.message).toContain("Nothing was changed");
      expect(mac.made).toEqual([]);
      expect(await hosts()).toHaveLength(1);
      return said.envelope.error.message;
    };
    const elsewhere = await refused(
      mac.onSocket(),
      [...REMINDERS, "--host", "Studio"],
      "usage",
    );
    expect(elsewhere).toContain("Studio is not this Mac's");
    for (const [version, why] of [
      ["", "this computer isn't a Mac"],
      ["26.4.1", "this Mac runs macOS 26.4.1"],
    ] as const) {
      const old = new Mac(target(), version).onSocket();
      const said = await refused(old, REMINDERS, "apple_bridge");
      expect(said).toContain(`a Mac on macOS 27 or later, and ${why}`);
    }
    expect((await owner.getPlugin("apple-reminders")).status).toBe(404);

    await mac.withKey().run([...REMINDERS, "--no-setup"]);
    await owner.setConnectorSettings("apple-reminders", {
      [KEY_SETTING]: "the key that works",
    });
    await owner.assignConnector("apple-reminders", studio.id);
    const before = (await owner.getPlugin("apple-reminders")).data;
    const assigned = await refused(mac.onSocket(), REMINDERS, "apple_bridge");
    expect(assigned).toContain("is set up on the connector host Studio");
    expect(assigned).toContain("plugins install apple-reminders --no-setup");
    expect((await owner.getPlugin("apple-reminders")).data).toEqual(before);
  });

  it("updates a plugin that another computer's host runs, from any computer, and says which host that is", async (context) => {
    const studio = await runningHost("Studio");
    await runningHost("The attic");
    const mac = new Mac(target());
    await mac.withKey().run([...REMINDERS, "--no-setup"]);
    await owner.setConnectorSettings("apple-reminders", {
      [KEY_SETTING]: "the key that works",
    });
    await owner.assignConnector("apple-reminders", studio.id);
    await owner.controlConnector("apple-reminders", "run");
    await runWhenAsked(studio.client, "apple-reminders", context.signal, []);

    for (const [version, movable] of [
      ["27.0", true],
      ["26.4.1", false],
      ["", false],
    ] as const) {
      const computer = new Mac(target(), version);
      for (const args of [REMINDERS, [...REMINDERS, "--host", "Studio"]]) {
        const updated = await computer.onSocket().run(args);
        expect(updated.code, updated.stderr).toBe(0);
        expect(updated.stdout).toContain("its connector runs on host Studio");
        expect(
          updated.stdout.includes("plugins assign apple-reminders --none"),
        ).toBe(movable);
      }
      expect(computer.made).toEqual([]);
    }
    const moved = await mac
      .onSocket()
      .refused([...REMINDERS, "--host", "The attic"]);
    expect(moved.envelope.error.code).toBe("apple_bridge");
    expect(moved.envelope.error.message).toContain("Nothing was changed");

    expect(mac.made).toEqual([]);
    expect(await hosts()).toHaveLength(2);
    expect((await owner.getPlugin("apple-reminders")).data.connector_host).toBe(
      studio.id,
    );
    const { client, id } = await startedOn(studio.client, "apple-reminders");
    const own = (await client.readOwnConnectorSettings(id)).data;
    expect(JSON.stringify(own)).toContain("the key that works");
  });

  it("gives the host's or the bridge's own reason when the bridge can't be installed, updates a bridge that is too old, and goes on once it can", async () => {
    const mac = new Mac(target());
    mac.grant("full-disk-access", "reminders");
    mac.write("old host");
    const cli = mac.onSocket().withEnv({ MARFA_TEST_FIRST_RUN_MS: "500" });
    const install = "host bridge install --json";
    const fails = async (refusal: string) => {
      mac.write("refuses bridge", refusal);
      const said = await cli.refused(REMINDERS);
      expect(said.code).toBe(1);
      expect(said.envelope.error.code).toBe("apple_bridge");
      expect(said.envelope.error.message).toContain(
        refusal.slice(refusal.indexOf(" ") + 1),
      );
      expect(said.envelope.error.message).toContain("To go on from there, run");
      expect(mac.log.at(-1)).toBe(install);
      mac.remove("refuses bridge");
    };
    const old = await cli.refused(REMINDERS);
    expect(old.envelope.error.code).toBe("apple_bridge");
    expect(old.envelope.error.message).toMatch(
      /too old.*marfa-connector-host update\n.*To go on from there, run: marfa/s,
    );
    expect(mac.log).toEqual([]);
    mac.remove("old host");

    for (const refusal of [
      "1 GitHub didn't answer.",
      "76 It did not start, so the previous version is back.",
      "77 The proof doesn't hold.",
    ]) {
      await fails(refusal);
      mac.write("old bridge");
    }

    mac.write("service", "turnedOffInLoginItems");
    const off = await cli.run(["--json", ...REMINDERS]);
    expect(off.code, off.stderr).toBe(6);
    expect(needed(off)).toEqual([
      ["bridge", expect.stringContaining("com.apple.LoginItems-Settings")],
    ]);
    expect(off.stdout).toContain("Login Items");
    const before = mac.log;
    mac.write("service", "on");
    mac.write("old bridge");
    const ran = await cli.run(REMINDERS);
    expect(ran.code, ran.stderr).toBe(0);
    expect(mac.log).toEqual([...before, install]);
  });

  it("approves again when Marfa didn't take the key, and not otherwise", async (context) => {
    const mac = new Mac(target());
    mac.grant("full-disk-access", "reminders");
    const mine = mac.onSocket();
    mac.write("cuts off");
    const gone = `${server.controlSocket}.gone`;
    let untaken: Outcome;
    try {
      untaken = await mine.run(REMINDERS);
    } finally {
      if (existsSync(gone)) renameSync(gone, server.controlSocket);
    }
    expect(untaken.code).not.toBe(0);
    expect(untaken.stderr).toContain("Marfa didn't take the key");
    expect(untaken.stdout + untaken.stderr).not.toContain(mac.keys[0]);
    mac.remove("cuts off");

    const ended = async (error?: string) => {
      const [ran] = await Promise.all([
        mine.run(REMINDERS),
        firstRun(mac, "apple-reminders", context.signal, error),
      ]);
      expect(ran.code, ran.stderr).toBe(error === undefined ? 0 : 1);
      return ran;
    };
    const failed = await ended(
      "Reminders has no data on this Mac yet. Open Reminders once.",
    );
    expect(failed.stderr).toContain("Open Reminders once");
    expect(failed.stderr).toContain("Then run this again:");
    expect(failed.stderr).not.toContain("To change what it was given");
    expect(failed.stderr).not.toContain(KEY_SETTING);
    await ended();
    expect(mac.keys).toHaveLength(2);
    expect(await keyInMarfa(mac, "apple-reminders")).toBe(mac.keys[1]);
  });

  it("moves to this Mac with --host once the plugin is assigned to none, with a key of this Mac's own", async (context) => {
    const old = new Mac(target());
    const mac = new Mac(target());
    for (const one of [old, mac]) one.grant("full-disk-access", "reminders");
    const [ran] = await Promise.all([
      old.onSocket().run(REMINDERS),
      firstRun(old, "apple-reminders", context.signal),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    const before = (await hosts())[0]!.id;
    await mac.onSocket().json(["hosts", "install", "New Mac"]);
    await owner.assignConnector("apple-reminders", null);
    const updated = await mac.onSocket().run(REMINDERS);
    expect(updated.code, updated.stderr).toBe(0);
    expect(updated.stdout).toContain("plugins install apple-reminders --host");
    expect(mac.keys).toEqual([]);

    const here = (await hosts()).find(({ id }) => id !== before)!.id;
    const [moved] = await Promise.all([
      mac.onSocket().run([...REMINDERS, "--host", here]),
      firstRun(mac, "apple-reminders", context.signal),
    ]);
    expect(moved.code, moved.stderr).toBe(0);
    expect((await owner.getPlugin("apple-reminders")).data.connector_host).toBe(
      here,
    );
    expect(await keyInMarfa(mac, "apple-reminders")).toBe(mac.keys[0]);
  });
});

// Last: the clock it moves ends the links and sign-ins made before.
describe("an owner who signed in too long ago", ON_MACOS, () => {
  let keychain: ReturnType<typeof ownKeychain>;
  let origin: string;

  beforeAll(async () => {
    origin = new URL(server.apiUrl).origin;
    keychain = ownKeychain();
    const scopes = [
      "schema.write",
      "connectors.manage",
      "*:write",
      "edge.*:write",
      "offline_access",
    ];
    const app = await approvedApp(server, scopes);
    await server.advanceClock(16 * MINUTE_MS);
    keepInKeychain(keychain.path, origin, {
      kind: "token",
      access_token: app.token,
      refresh_token: app.refreshToken,
      expires_at: null,
      client_id: app.clientId,
      scope: scopes.join(" "),
      token_endpoint: `${origin}/oauth/token`,
      revocation_endpoint: null,
    });
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(() => keychain?.remove());

  it("confirms in the browser before this computer becomes the host and goes on with the new sign-in, or lists that step without a terminal", async (context) => {
    const here = new Computer();
    const cli = new Cli(requireBinary(), origin, undefined).withEnv({
      ...here.env(),
      MARFA_KEYCHAIN: keychain.path,
    });
    const listed = await cli.run(["--json", ...TODOIST]);
    expect(listed.code, listed.stderr).toBe(6);
    expect((JSON.parse(listed.stdout) as Answered).missing).toMatchObject([
      { step: "setting" },
      {
        step: "host",
        command: expect.stringContaining("login --fresh-sign-in"),
      },
    ]);
    expect(here.has("opened")).toBe(false);

    const confirm = async () => {
      const page = await pollUntil(
        "the browser to open",
        () => (here.has("opened") ? here.read("opened") : undefined),
        context.signal,
      );
      const code = new URL(page).searchParams.get("user_code")!;
      const cookie = await signInOwnerWithPassword(origin, origin, TEST_OWNER);
      await checkDeviceCode(origin, origin, cookie, code);
      const consent = `${origin}/auth/device/consent`;
      const drawn = await fetch(`${consent}?user_code=${code}`, {
        headers: { cookie },
      });
      const answered = await fetch(consent, {
        method: "POST",
        headers: {
          cookie,
          origin,
          "content-type": "application/x-www-form-urlencoded",
        },
        body: new URLSearchParams([
          ["user_code", code],
          ["decision", "approve"],
          ...asDrawn(await drawn.text()),
        ]),
      });
      expect(answered.status).toBe(200);
      const host = await pollUntil(
        "the host to be linked",
        () =>
          here.has("host/host.key")
            ? here.read("host/host.key").trim() || undefined
            : undefined,
        context.signal,
      );
      await runWhenAsked(
        new MarfaClient({ baseUrl: server.apiUrl, apiKey: host }),
        "todoist",
        context.signal,
        [task("Bake")],
      );
    };
    const [ran] = await Promise.all([
      cli.runAtTerminal(TODOIST, TOKEN, { prompt: TOKEN_PROMPT }),
      confirm(),
    ]);
    expect(ran.code, ran.stdout).toBe(0);
    expect(ran.stdout).toContain("1 task arrived");
    expect(await hosts()).toHaveLength(1);
  });
});
