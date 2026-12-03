import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { signInOwnerWithPassword } from "../client/owner-session.js";
import { everythingOffered } from "./approval-form.js";
import { checkDeviceCode } from "./device-check.js";
import { parseEnvFile, redactSetupProof, TEST_OWNER } from "./target.js";
import {
  groupOf,
  readExit,
  signalGroup,
  stopWithSignal,
  STOP_GRACE_MS,
  waitUntilGone,
  type ServerExit,
  type StopSignal,
} from "./server-process.js";
import { onCleanup, tempFolder } from "./temp-folder.js";

export type { ServerExit, StopSignal };

export interface FreshServer {
  apiUrl: string;
  managementKey: string;
  controlSocket: string;
  ownerCookie: string;
  workingKey: string;
  sqlitePath: string;
  stateDir: string;
  signal(name: StopSignal): void;
  exit(): Promise<ServerExit>;
  restart(
    arg?: (() => void | Promise<void>) | RestartOptions,
  ): Promise<ServerExit>;
  advanceClock(ms: number): Promise<string>;
  pauseClock(paused: boolean): Promise<number>;
  clockOffsetMs: number;
  /** The fault is cleared by `clearFault`, `restart` and `stop`, so none outlives the fixture that set it. */
  setFault(spec: string): Promise<void>;
  clearFault(name?: string): Promise<void>;
  faults(): Promise<ArmedFault[]>;
  waitForHold(name: string, count?: number, timeoutMs?: number): Promise<void>;
  waitForQueuedWrite(
    action: string,
    count?: number,
    timeoutMs?: number,
  ): Promise<void>;
  image(): Promise<string>;
  output(): Promise<string>;
  scratch(): Promise<string[]>;
  stop(): Promise<void>;
}

export interface ArmedFault {
  name: string;
  arg: string | null;
  waiting: number;
  fired: number;
  held_when_answered?: string[];
}

export interface RestartOptions {
  signal?: StopSignal;
  whileStopped?: () => void | Promise<void>;
  env?: Record<string, string>;
}

export interface DatabaseFiles {
  db: string;
  wal: string;
  shm: string;
}

export interface RefusedBoot extends ServerExit {
  output: string;
  stateDir: string;
  sqlitePath: string;
  before: DatabaseFiles;
  after: DatabaseFiles;
  stop(): Promise<void>;
}

export const FRESH_SERVER_LOGS = "fresh-server-logs";

const conformanceRoot = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
);

const BOOT_BUDGET_MS = 240_000;

export const FRESH_SERVER_TIMEOUT_MS = BOOT_BUDGET_MS + 30_000;

const unstopped = new Set<() => Promise<void>>();

export async function stopFreshServers(): Promise<void> {
  const stopped = await Promise.allSettled([...unstopped].map((s) => s()));
  const failures = stopped.flatMap((r) =>
    r.status === "rejected" ? [r.reason as unknown] : [],
  );
  if (failures.length === 1) throw failures[0];
  if (failures.length > 1) {
    throw new AggregateError(failures, "fixture servers failed to stop");
  }
}

export function runScript(
  command: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): Promise<{ status: number | null; output: string }> {
  return new Promise((resolveRun) => {
    const child = spawn(command, args, {
      cwd: conformanceRoot,
      env,
      stdio: ["ignore", "pipe", "pipe"],
      // Bounded, so a script that hangs is killed rather than left behind.
      timeout: BOOT_BUDGET_MS,
    });
    let output = "";
    child.stdout.setEncoding("utf8").on("data", (chunk: string) => {
      output += chunk;
    });
    child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
      output += chunk;
    });
    child.once("error", (err) => {
      resolveRun({ status: null, output: `${output}${String(err)}` });
    });
    child.once("close", (status) => {
      resolveRun({ status, output });
    });
  });
}

async function mintWorkingKey(
  apiUrl: string,
  managementKey: string,
  label: string,
): Promise<string> {
  const response = await fetch(`${apiUrl}/keys`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${managementKey}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ label: `${label}-working`, source: label }),
  });
  const body = (await response.json()) as { key?: unknown };
  if (response.status !== 201 || typeof body.key !== "string") {
    throw new Error(
      `the working key's mint answered ${String(response.status)}: ${JSON.stringify(body)}`,
    );
  }
  return body.key;
}

/** Settings a fixture names reach the target as `--env` arguments, which win over these pins. */
function serverEnv(program?: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    // The script pins the port to `MARFA_PORT` when one is set, and the run's own server may already hold it.
    MARFA_PORT: "",
    // Pinned off so a fixture that does not ask for the limiter inherits none from whoever started the run.
    MARFA_RATE_LIMIT_ENABLED: "false",
    MARFA_ENRICHMENT_ENABLED: "false",
    MARFA_ENRICHMENT_OCR_ENABLED: "false",
    ...(program === undefined ? {} : { MARFA_SERVER_BIN: program }),
  };
}

function envArgs(settings: Record<string, string>): string[] {
  return Object.entries(settings).flatMap(([name, value]) => [
    "--env",
    `${name}=${value}`,
  ]);
}

function tsxBinary(): string {
  const tsx = resolve(conformanceRoot, "node_modules/.bin/tsx");
  if (!existsSync(tsx)) {
    throw new Error("no tsx binary in this checkout; run pnpm install first");
  }
  return tsx;
}

const SERVER_SCRIPT = resolve(conformanceRoot, "scripts/marfa-server.ts");

/** Stdout and stderr both, as the server warns on stderr. Not blocking, so a fake server in the same process keeps answering while it runs. */
export async function serverOutput(state: string): Promise<string> {
  const logged = await runScript(
    tsxBinary(),
    [SERVER_SCRIPT, "log", "--state", state],
    serverEnv(),
  );
  if (logged.status !== 0) {
    throw new Error(`the target did not give its log:\n${logged.output}`);
  }
  return logged.output;
}

/** Before `down`, which clears the log with the rest of the state. */
export function keepStatusLog(state: string): void {
  const destination = process.env.MARFA_STATUS_LOGS;
  const log = join(state, "server.log");
  if (destination !== undefined && destination !== "" && existsSync(log)) {
    mkdirSync(destination, { recursive: true });
    writeFileSync(
      join(destination, `${basename(state)}.log`),
      redactSetupProof(readFileSync(log, "utf8")),
    );
  }
}

export async function bootFreshServer(
  label: string,
  extraEnv: Record<string, string> = {},
  program?: string,
): Promise<FreshServer> {
  const tsx = tsxBinary();
  const state = tempFolder(`marfa-${label}-`);
  const run = (
    command: "up" | "down" | "restart",
    more: Record<string, string> = {},
    ...options: string[]
  ) =>
    runScript(
      tsx,
      [
        SERVER_SCRIPT,
        command,
        "--state",
        state,
        ...envArgs({ ...extraEnv, ...more }),
        ...options,
      ],
      serverEnv(program),
    );
  const adapter = (...words: string[]) =>
    runScript(tsx, [SERVER_SCRIPT, ...words, "--state", state], serverEnv());
  let armed = false;

  const booting = run("up");
  let stopping: Promise<void> | undefined;
  const stop = (): Promise<void> => {
    stopping ??= (async () => {
      // `down` finds the server through the pid file `up` writes, so one still booting is waited for rather than left to come up after.
      await booting;
      // A held run would keep the server from stopping.
      if (armed) await adapter("fault", "clear").catch(() => undefined);
      keepStatusLog(state);
      const down = await run("down");
      if (down.status !== 0) {
        throw new Error(
          `could not stop the server booted into ${state}, whose state is left in place:\n${down.output}`,
        );
      }
      rmSync(state, { recursive: true, force: true });
    })().finally(() => unstopped.delete(stop));
    return stopping;
  };
  unstopped.add(stop);
  // A failed fixture or an interrupted run did not reach `stop`; `down` ends the server and removes its control folder, which lies outside the run folder.
  onCleanup(() => {
    if (!unstopped.has(stop)) return;
    spawnSync(
      tsx,
      [SERVER_SCRIPT, "down", "--state", state, ...envArgs(extraEnv)],
      { cwd: conformanceRoot, env: serverEnv(), timeout: BOOT_BUDGET_MS },
    );
  });

  const up = await booting;
  if (up.status !== 0) {
    // A failed boot may have left a server running, since the script spawns
    // it before the health wait; `stop` finds it through the pid file.
    const stopped = await stop().then(
      () => "",
      (err: unknown) => `\n${String(err)}`,
    );
    throw new Error(
      `could not boot a server into ${state}:\n${up.output}${stopped}`,
    );
  }

  const env = parseEnvFile(readFileSync(join(state, "env"), "utf8"));
  const apiUrl = env.MARFA_API_URL;
  const managementKey = env.MARFA_MANAGEMENT_KEY;
  if (!apiUrl || !managementKey) {
    await stop();
    throw new Error(`the boot into ${state} wrote an incomplete env file`);
  }
  let workingKey: string;
  try {
    workingKey = await mintWorkingKey(apiUrl, env.MARFA_API_KEY!, label);
  } catch (err) {
    await stop();
    throw err;
  }

  let signaledAt: number | undefined;
  let signaledWith: StopSignal | undefined;
  const signal = (name: StopSignal): void => {
    signaledAt = Date.now();
    signaledWith = name;
    signalGroup(groupOf(state), name);
  };
  const exit = async (): Promise<ServerExit> => {
    if (!(await waitUntilGone(groupOf(state), Date.now() + STOP_GRACE_MS))) {
      throw new Error(
        `the server under ${state} was still running ${String(STOP_GRACE_MS)}ms after it was asked to end`,
      );
    }
    return readExit(state, signaledAt, signaledWith === "SIGKILL");
  };
  const listFaults = async (): Promise<{
    faults: ArmedFault[];
    queued_writes: (string | null)[];
  }> => {
    const listed = await adapter("fault", "list");
    const line = listed.output
      .split("\n")
      .find((candidate) => candidate.startsWith("{"));
    if (listed.status !== 0 || line === undefined) {
      throw new Error(`the target did not list its faults:\n${listed.output}`);
    }
    return JSON.parse(line) as {
      faults: ArmedFault[];
      queued_writes: (string | null)[];
    };
  };
  const listArmedFaults = async (): Promise<ArmedFault[]> =>
    (await listFaults()).faults;
  let ownerCookie = env.MARFA_OWNER_COOKIE;
  const server: FreshServer = {
    apiUrl,
    managementKey,
    controlSocket: env.MARFA_CONTROL_SOCKET!,
    get ownerCookie(): string {
      if (ownerCookie === undefined) {
        throw new Error(
          `the server booted into ${state} has no owner sign-in, so there is no owner cookie`,
        );
      }
      return ownerCookie;
    },
    workingKey,
    sqlitePath: join(state, "marfa.db"),
    stateDir: state,
    signal,
    exit,
    async restart(arg) {
      const options: RestartOptions =
        typeof arg === "function" ? { whileStopped: arg } : (arg ?? {});
      const name = options.signal ?? "SIGTERM";
      armed = false;
      let ended: ServerExit;
      let again: { status: number | null; output: string };
      if (options.whileStopped === undefined) {
        again = await run("restart", options.env, "--signal", name.slice(3));
        const previous = /previous exit (\{.*\})/.exec(again.output);
        if (again.status !== 0 || previous === null) {
          throw new Error(
            `could not restart the server in ${state}:\n${again.output}`,
          );
        }
        ended = JSON.parse(previous[1]!) as ServerExit;
      } else {
        signaledAt = Date.now();
        ended = await stopWithSignal(state, name);
        await options.whileStopped();
        again = await run("up", options.env);
        if (again.status !== 0) {
          throw new Error(
            `could not boot the server again into ${state}:\n${again.output}`,
          );
        }
      }
      const after = parseEnvFile(readFileSync(join(state, "env"), "utf8"));
      if (!after.MARFA_API_URL || !after.MARFA_MANAGEMENT_KEY) {
        throw new Error(
          `the second boot into ${state} wrote an incomplete env`,
        );
      }
      server.apiUrl = after.MARFA_API_URL;
      server.controlSocket = after.MARFA_CONTROL_SOCKET!;
      ownerCookie = after.MARFA_OWNER_COOKIE;
      if (after.MARFA_MANAGEMENT_KEY !== server.managementKey) {
        server.managementKey = after.MARFA_MANAGEMENT_KEY;
        server.workingKey = await mintWorkingKey(
          server.apiUrl,
          after.MARFA_API_KEY!,
          label,
        );
      }
      return ended;
    },
    clockOffsetMs: Number(extraEnv.MARFA_TEST_CLOCK_OFFSET_MS ?? 0),
    async pauseClock(paused) {
      const result = await adapter("clock", paused ? "pause" : "resume");
      const line = result.output
        .split("\n")
        .find((candidate) => candidate.startsWith("{"));
      if (result.status !== 0 || line === undefined)
        throw new Error(
          `the target did not pause or resume its clock: ${result.output}`,
        );
      return Date.parse((JSON.parse(line) as { now: string }).now);
    },
    async advanceClock(ms) {
      const moved = await adapter("clock", "advance", String(ms));
      if (moved.status !== 0) {
        throw new Error(
          `the target did not move its clock by ${String(ms)} ms:\n${moved.output}`,
        );
      }
      server.clockOffsetMs += ms;
      return moved.output;
    },
    async image() {
      const to = tempFolder("marfa-image-");
      const taken = await adapter("image", "--to", to);
      if (taken.status !== 0) {
        rmSync(to, { recursive: true, force: true });
        throw new Error(`the target took no image:\n${taken.output}`);
      }
      return to;
    },
    async setFault(spec) {
      const set = await adapter("fault", "set", spec);
      if (set.status !== 0) {
        throw new Error(`the target refused the fault ${spec}:\n${set.output}`);
      }
      armed = true;
    },
    async clearFault(name) {
      const cleared = await adapter("fault", "clear", ...(name ? [name] : []));
      if (cleared.status !== 0) {
        throw new Error(`the target did not clear a fault:\n${cleared.output}`);
      }
    },
    faults: listArmedFaults,
    async output() {
      const logged = await adapter("log");
      if (logged.status !== 0) {
        throw new Error(`the target did not give its log:\n${logged.output}`);
      }
      return logged.output;
    },
    async scratch() {
      const held = await adapter("scratch");
      const line = held.output
        .split("\n")
        .find((candidate) => candidate.startsWith("{"));
      if (held.status !== 0 || line === undefined) {
        throw new Error(
          `the target did not name its working files:\n${held.output}`,
        );
      }
      return (JSON.parse(line) as { files: string[] }).files;
    },
    async waitForHold(name, count = 1, timeoutMs = 60_000) {
      const deadline = Date.now() + timeoutMs;
      let seen = 0;
      for (;;) {
        seen =
          (await listArmedFaults()).find((fault) => fault.name === name)
            ?.waiting ?? 0;
        if (seen >= count) return;
        if (Date.now() > deadline) {
          throw new Error(
            `${String(seen)} of ${String(count)} callers waited at ${name} after ${String(timeoutMs)}ms`,
          );
        }
        await new Promise((resolveWait) => setTimeout(resolveWait, 100));
      }
    },
    async waitForQueuedWrite(action, count = 1, timeoutMs = 60_000) {
      const deadline = Date.now() + timeoutMs;
      let seen = 0;
      for (;;) {
        seen = (await listFaults()).queued_writes.filter(
          (queued) => queued === action,
        ).length;
        if (seen >= count) return;
        if (Date.now() > deadline) {
          throw new Error(
            `${String(seen)} of ${String(count)} ${action} writes were queued on the writer after ${String(timeoutMs)}ms`,
          );
        }
        await new Promise((resolveWait) => setTimeout(resolveWait, 100));
      }
    },
    stop,
  };
  return server;
}

const DATABASE_SUFFIXES = { db: "", wal: "-wal", shm: "-shm" } as const;

export interface RefusedBootOptions {
  prepare?: (sqlitePath: string, stateDir: string) => void | Promise<void>;
  extraEnv?: Record<string, string>;
}

function fingerprint(sqlitePath: string): DatabaseFiles {
  const of = (suffix: string): string => {
    const path = `${sqlitePath}${suffix}`;
    return existsSync(path)
      ? createHash("sha256").update(readFileSync(path)).digest("hex")
      : "absent";
  };
  return {
    db: of(DATABASE_SUFFIXES.db),
    wal: of(DATABASE_SUFFIXES.wal),
    shm: of(DATABASE_SUFFIXES.shm),
  };
}

export async function bootRefused(
  label: string,
  options: RefusedBootOptions = {},
): Promise<RefusedBoot> {
  const tsx = tsxBinary();
  const state = tempFolder(`marfa-${label}-`);
  const sqlitePath = join(state, "marfa.db");
  let stopping: Promise<void> | undefined;
  const stop = (): Promise<void> => {
    stopping ??= Promise.resolve(
      rmSync(state, { recursive: true, force: true }),
    ).finally(() => unstopped.delete(stop));
    return stopping;
  };
  unstopped.add(stop);

  try {
    await options.prepare?.(sqlitePath, state);
    const before = fingerprint(sqlitePath);
    const refused = await runScript(
      tsx,
      [
        SERVER_SCRIPT,
        "refused",
        "--state",
        state,
        ...envArgs(options.extraEnv ?? {}),
      ],
      serverEnv(),
    );
    if (refused.status !== 0) {
      throw new Error(
        `the server booted into ${state} was not refused:\n${refused.output}`,
      );
    }
    const ended = readExit(state, undefined, false);
    return {
      ...ended,
      output: redactSetupProof(await serverOutput(state)),
      stateDir: state,
      sqlitePath,
      before,
      after: fingerprint(sqlitePath),
      stop,
    };
  } catch (err) {
    await stop();
    throw err;
  }
}

export interface DevicePoll {
  status: number;
  body: {
    error?: string;
    access_token?: string;
    refresh_token?: string;
    token_type?: string;
    scope?: string;
  };
}

export interface DeviceFlow {
  clientId: string;
  registeredScope: string;
  interval: number;
  poll(): Promise<DevicePoll>;
  approve(): Promise<void>;
  deny(): Promise<void>;
  deviceCode: string;
  userCode: string;
  link: string;
  origin: string;
}

export async function startDeviceFlow(
  server: FreshServer,
  scopes?: readonly string[],
  options: {
    grantTypes?: readonly string[];
    redirectUris?: readonly string[];
    responseTypes?: readonly string[];
    registeredScope?: string;
  } = {},
): Promise<DeviceFlow> {
  const owner = TEST_OWNER;

  const discovery = (await (
    await fetch(`${server.apiUrl}/.well-known/oauth-authorization-server`)
  ).json()) as {
    registration_endpoint: string;
    device_authorization_endpoint: string;
    token_endpoint: string;
    scopes_supported: string[];
  };
  const registered = (await (
    await fetch(discovery.registration_endpoint, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        client_name: "conformance",
        application_type: "native",
        grant_types: options.grantTypes ?? [
          "urn:ietf:params:oauth:grant-type:device_code",
          "refresh_token",
        ],
        response_types: options.responseTypes ?? [],
        ...(options.redirectUris === undefined
          ? {}
          : { redirect_uris: options.redirectUris }),
        ...(options.registeredScope === undefined
          ? {}
          : { scope: options.registeredScope }),
        token_endpoint_auth_method: "none",
      }),
    })
  ).json()) as { client_id: string; scope: string };

  const code = (await (
    await fetch(discovery.device_authorization_endpoint, {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        client_id: registered.client_id,
        scope: (
          scopes ??
          discovery.scopes_supported.filter(
            (scope) =>
              ![
                "instance.read",
                "instance.maintain",
                "connectors.manage",
                "blobs.manage",
                "backups.manage",
                "sign_ins.manage",
                "keys.manage",
              ].includes(scope),
          )
        ).join(" "),
      }),
    })
  ).json()) as {
    device_code: string;
    user_code: string;
    verification_uri_complete: string;
    interval: number;
  };
  const origin = new URL(code.verification_uri_complete).origin;

  const ownerSession = (): Promise<string> =>
    signInOwnerWithPassword(origin, origin, owner);

  return {
    clientId: registered.client_id,
    registeredScope: registered.scope,
    interval: code.interval,
    deviceCode: code.device_code,
    userCode: code.user_code,
    link: code.verification_uri_complete,
    origin,
    async poll() {
      const response = await fetch(discovery.token_endpoint, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "urn:ietf:params:oauth:grant-type:device_code",
          device_code: code.device_code,
          client_id: registered.client_id,
        }),
      });
      return {
        status: response.status,
        body: (await response.json()) as DevicePoll["body"],
      };
    },
    async approve() {
      const cookie = await ownerSession();
      // Redirects are not followed, so a refusal fails here rather than as a pending poll later.
      await checkDeviceCode(origin, origin, cookie, code.user_code);
      const consent = await fetch(
        `${origin}/auth/device/consent?user_code=${encodeURIComponent(code.user_code)}`,
        { headers: { cookie }, redirect: "manual" },
      );
      if (consent.status !== 200) {
        throw new Error(
          `the consent screen was refused: ${String(consent.status)} ${consent.headers.get("location") ?? ""}`,
        );
      }
      const html = await consent.text();
      const form = new URLSearchParams([
        ["user_code", code.user_code],
        ["decision", "approve"],
        ...everythingOffered(html),
      ]);
      const approved = await fetch(`${origin}/auth/device/consent`, {
        method: "POST",
        redirect: "manual",
        headers: {
          cookie,
          origin,
          "content-type": "application/x-www-form-urlencoded",
        },
        body: form,
      });
      const answer = await approved.text();
      if (
        approved.status !== 200 ||
        !answer.includes("Your device is connected")
      ) {
        throw new Error(
          `the owner's approval was not taken: ${String(approved.status)}`,
        );
      }
    },
    async deny() {
      const cookie = await ownerSession();
      await checkDeviceCode(origin, origin, cookie, code.user_code);
      const denied = await fetch(`${origin}/auth/device/consent`, {
        method: "POST",
        redirect: "manual",
        headers: {
          cookie,
          origin,
          "content-type": "application/x-www-form-urlencoded",
        },
        body: new URLSearchParams({
          user_code: code.user_code,
          decision: "deny",
        }),
      });
      if (denied.status !== 200) {
        throw new Error(
          `the owner's denial was refused: ${String(denied.status)}`,
        );
      }
    },
  };
}

export async function approvedApp(
  server: FreshServer,
  scopes?: readonly string[],
  registeredScope?: string,
): Promise<{ token: string; clientId: string; refreshToken?: string }> {
  const flow = await startDeviceFlow(server, scopes, { registeredScope });
  await flow.approve();
  const answer = await flow.poll();
  if (answer.body.access_token === undefined) {
    throw new Error("the approved device flow answered no access token");
  }
  return {
    token: answer.body.access_token,
    clientId: flow.clientId,
    refreshToken: answer.body.refresh_token,
  };
}

export async function refreshedAppToken(
  server: FreshServer,
  clientId: string,
  refreshToken: string,
): Promise<string> {
  const response = await fetch(`${server.apiUrl}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "refresh_token",
      refresh_token: refreshToken,
      client_id: clientId,
    }),
  });
  const body = (await response.json()) as DevicePoll["body"];
  if (response.status !== 200 || body.access_token === undefined) {
    throw new Error(
      `the refresh was refused: ${String(response.status)} ${JSON.stringify(body)}`,
    );
  }
  return body.access_token;
}

export async function approvedAppToken(
  server: FreshServer,
  scopes?: readonly string[],
): Promise<string> {
  return (await approvedApp(server, scopes)).token;
}
