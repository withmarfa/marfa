import { controlRequest } from "../src/utils/control-request.js";
import { mkdtempSync, chmodSync } from "node:fs";
import { socketRoot } from "../src/utils/socket-root.js";
import {
  CONTROL_FOLDER_PATTERN,
  OWNER_FILE,
  sweepSocketRoot,
} from "../src/utils/stale-folders.js";
import { createServer } from "node:net";
/**
 * Boot the server `MARFA_SERVER_BIN` names for the suite, mint its first key, and write the env file the run sources. The restore drill imports `bootServer` and `stopServer`.
 *
 * ```
 * tsx scripts/marfa-server.ts up [--state <dir>] [--port <n>] [--env K=V ...]
 * tsx scripts/marfa-server.ts down|status|log|scratch [--state <dir>]
 * tsx scripts/marfa-server.ts refused [--state <dir>] [--env K=V ...]
 * tsx scripts/marfa-server.ts restart [--state <dir>] [--signal TERM|INT|KILL] [--env K=V ...]
 * tsx scripts/marfa-server.ts clock [--state <dir>] advance <ms>|pause|resume
 * tsx scripts/marfa-server.ts fault [--state <dir>] set <name>[=<arg>] | clear [<name>] | list
 * ```
 *
 * On a port it picks, the server is reached at `http://localhost:<port>`, which is also its sign-in address: passkeys refuse an IP address.
 *
 * `stopServer` stops and nothing more, because the restore drill reads the database of a server it has just stopped.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  cpSync,
  existsSync,
  readdirSync,
  mkdirSync,
  openSync,
  readFileSync,
  rmSync,
  lstatSync,
  closeSync,
  writeFileSync,
  statSync,
} from "node:fs";
import { basename, dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  maskInActions,
  parseEnvFile,
  redactSetupProof,
  TEST_OWNER,
  renderEnvFile,
} from "../src/utils/target.js";
import { authenticateOwner } from "../src/client/owner-session.js";
import { silenceTelemetry } from "../../vitest.shared.js";
import { FRESH_SERVER_LOGS } from "../src/utils/fresh-server.js";
import {
  groupOf,
  recordedGroupAlive,
  signalGroup,
  STOP_SIGNALS,
  stopWithSignal,
  type StopSignal,
  waitUntilGone,
} from "../src/utils/server-process.js";

const HEALTH_BUDGET_MS = 180_000;
const HEALTH_POLL_MS = 250;
const SHUTDOWN_BUDGET_MS = 20_000;
const REFUSAL_BUDGET_MS = 60_000;

const RUN_SERVER = resolve(
  dirname(fileURLToPath(import.meta.url)),
  "run-server.mjs",
);

interface Args {
  command:
    | "up"
    | "down"
    | "status"
    | "refused"
    | "restart"
    | "clock"
    | "fault"
    | "image"
    | "log"
    | "scratch";
  state: string;
  to?: string;
  port?: number;
  env: Record<string, string>;
  signal: StopSignal;
  words: string[];
}

export interface BootOptions {
  state: string;
  port?: number;
  controlOnly?: boolean;
  /** How often a restart looks for the old server's end and the new one's answer. */
  pollMs?: number;
  env?: Record<string, string>;
}

const COMMANDS = [
  "up",
  "down",
  "status",
  "refused",
  "restart",
  "clock",
  "fault",
  "image",
  "log",
  "scratch",
] as const;

function parseArgs(argv: string[]): Args {
  const [command, ...rest] = argv;
  if (!COMMANDS.some((known) => known === command)) {
    throw new Error(
      "usage: marfa-server.ts up|refused [--state <dir>] [--port <n>] [--env K=V ...] | restart [--state <dir>] [--signal TERM|INT|KILL] [--env K=V ...] | down|status [--state <dir>] | clock [--state <dir>] advance <ms>|pause|resume | fault [--state <dir>] set <name>[=<arg>] | clear [<name>] | list | image [--state <dir>] --to <dir> | log [--state <dir>] | scratch [--state <dir>]",
    );
  }
  const args: Args = {
    command: command as Args["command"],
    state: resolve(".marfa-state"),
    env: {},
    signal: "SIGTERM",
    words: [],
  };
  for (let i = 0; i < rest.length; i++) {
    const arg = rest[i];
    if (arg === "--state") {
      args.state = resolve(rest[++i] ?? "");
    } else if (arg === "--port") {
      args.port = Number(rest[++i]);
      if (!Number.isInteger(args.port) || args.port < 0 || args.port > 65_535) {
        throw new Error("--port needs an integer from 0 to 65535");
      }
    } else if (arg === "--to" && args.command === "image") {
      args.to = resolve(rest[++i] ?? "");
    } else if (arg === "--env") {
      const pair = rest[++i] ?? "";
      const eq = pair.indexOf("=");
      if (eq <= 0) throw new Error("--env needs K=V");
      args.env[pair.slice(0, eq)] = pair.slice(eq + 1);
    } else if (arg === "--signal") {
      const name = `SIG${(rest[++i] ?? "").toUpperCase()}`;
      const signal = STOP_SIGNALS.find((known) => known === name);
      if (signal === undefined)
        throw new Error("--signal needs TERM, INT or KILL");
      args.signal = signal;
    } else if (
      (args.command === "clock" || args.command === "fault") &&
      arg !== undefined &&
      !arg.startsWith("--")
    ) {
      args.words.push(arg);
    } else {
      throw new Error(`unexpected argument: ${arg ?? ""}`);
    }
  }
  return args;
}

function paths(state: string) {
  return {
    log: resolve(state, "server.log"),
    stderr: resolve(state, "server.stderr"),
    clock: resolve(state, "clock-offset"),
    pid: resolve(state, "server.pid"),
    exit: resolve(state, "server.exit"),
    db: resolve(state, "marfa.db"),
    blobs: resolve(state, "blobs"),
    env: resolve(state, "env"),
    statusLogs: resolve(state, FRESH_SERVER_LOGS),
  };
}

function namedPort(raw: string | undefined): number | undefined {
  if (raw === undefined || raw.trim() === "") return undefined;
  const port = Number(raw);
  if (!Number.isInteger(port) || port < 0 || port > 65_535) {
    throw new Error(
      `MARFA_PORT is set to ${raw}, which is not a port; unset it or give a number`,
    );
  }
  return port;
}

function hookFreeRun(env: NodeJS.ProcessEnv = process.env): boolean {
  return env.CONFORMANCE_SERVER_HOOK_FREE === "true";
}

const MEASURING_SETTINGS = {
  rate_limit_enabled: false,
  enrichment_enabled: false,
  enrichment_ocr_enabled: false,
};

const SEEDED_BY_NAME: Record<string, "text" | "boolean"> = {
  MARFA_BACKUP_PATH: "text",
  MARFA_OBJECT_STORE_BUCKET: "text",
  MARFA_OBJECT_STORE_REGION: "text",
  MARFA_OBJECT_STORE_ENDPOINT: "text",
  MARFA_OBJECT_STORE_PATH_STYLE: "boolean",
  MARFA_OBJECT_STORE_PREFIX: "text",
  MARFA_OBJECT_STORE_ACCESS_KEY_ID: "text",
  MARFA_OBJECT_STORE_SECRET_ACCESS_KEY: "text",
  MARFA_HEARTBEAT_URL: "text",
  MARFA_POSTHOG_HOST: "text",
  MARFA_POSTHOG_PROJECT_TOKEN: "text",
  MARFA_ALLOW_PRIVATE_ADDRESSES: "boolean",
};

function storedFrom(env: Record<string, string | undefined>) {
  const body: Record<string, string | boolean> = {};
  for (const [name, kind] of Object.entries(SEEDED_BY_NAME)) {
    const value = env[name];
    if (value === undefined || value === "") continue;
    const key = name.slice("MARFA_".length).toLowerCase();
    body[key] = kind === "boolean" ? /^(true|1|yes|on)$/i.test(value) : value;
  }
  return body;
}

/** It is never guessed: a release build without the test hooks would boot and fail every fixture that needs them. */
export function serverProgram(env: NodeJS.ProcessEnv = process.env): string {
  const program = env.MARFA_SERVER_BIN;
  if (program === undefined || program === "") {
    throw new Error(
      "MARFA_SERVER_BIN names no server; build one with `cargo build --release -p marfa-server --features test-hooks` under core/ and set it to core/target/release/marfa-server",
    );
  }
  const path = resolve(program);
  if (!existsSync(path) || !statSync(path).isFile()) {
    throw new Error(`MARFA_SERVER_BIN names ${path}, which is not a file`);
  }
  return path;
}

function readPid(pidFile: string): number | undefined {
  if (!existsSync(pidFile)) return undefined;
  const pid = Number(readFileSync(pidFile, "utf8").trim());
  return Number.isInteger(pid) && pid > 0 ? pid : undefined;
}

function logTail(p: ReturnType<typeof paths>): string {
  const tail = (path: string) =>
    existsSync(path)
      ? redactSetupProof(
          readFileSync(path, "utf8").split("\n").slice(-40).join("\n"),
        )
      : "";
  const out = tail(p.log);
  const err = tail(p.stderr);
  if (out === "" && err === "") return "(no log written)";
  return err === "" ? out : `${out}\n--- stderr ---\n${err}`;
}

function bootOutput(started: Started, p: ReturnType<typeof paths>): string {
  const since = (path: string, start: number) =>
    existsSync(path) ? readFileSync(path).subarray(start).toString("utf8") : "";
  return `${since(p.log, started.logStart)}\n${since(p.stderr, started.errStart)}`;
}

function describeExit(exitFile: string): string {
  return existsSync(exitFile)
    ? readFileSync(exitFile, "utf8")
    : "(no exit record)";
}

/** A boot onto a damaged database file reports `down` as soon as any statement meets a damaged page, so a boot that waited for 200 would depend on whether its first poll beat that statement. */
function reportsHealth(status: number, text: string): boolean {
  if (status !== 503) return false;
  try {
    const report = JSON.parse(text) as { components?: unknown };
    return typeof report.components === "object" && report.components !== null;
  } catch {
    return false;
  }
}

/** Gives up the moment the server ends, so a refused boot is reported as that and not after the budget. */
async function waitForHealth(
  started: Started,
  p: ReturnType<typeof paths>,
  pollMs = HEALTH_POLL_MS,
): Promise<string> {
  let url: string | undefined;
  let lastFailure = "no readiness record";
  const deadline = Date.now() + HEALTH_BUDGET_MS;
  while (Date.now() < deadline) {
    if (started.ended()) {
      throw new Error(
        `the server ended before readiness: ${describeExit(p.exit)}. Log tail:\n${logTail(p)}`,
      );
    }
    if (!url && existsSync(p.log)) {
      // A restart appends to the log: only complete records from this boot identify its listener, as an old port may now belong to anyone.
      const lines = readFileSync(p.log)
        .subarray(started.logStart)
        .toString("utf8")
        .split("\n");
      for (const line of lines.slice(0, -1)) {
        let record: { message?: unknown };
        try {
          record = JSON.parse(line) as typeof record;
        } catch {
          continue;
        }
        if (typeof record?.message !== "string") continue;
        const match = /^Marfa server listening on port ([0-9]+)$/.exec(
          record.message,
        );
        if (match) {
          const port = Number(match[1]);
          if (port > 0 && port <= 65_535) url = `http://127.0.0.1:${port}`;
        }
      }
    }
    if (url) {
      try {
        const response = await fetch(`${url}/health`, {
          signal: AbortSignal.timeout(5_000),
          headers: { Connection: "close" },
        });
        const text = await response.text();
        if (
          (response.ok || reportsHealth(response.status, text)) &&
          !started.ended()
        ) {
          return await reachedAt(url);
        }
        lastFailure = `HTTP ${response.status}`;
      } catch (error) {
        lastFailure =
          error instanceof Error
            ? `${error.message}; cause: ${String(error.cause)}`
            : String(error);
      }
    }
    await new Promise((r) => setTimeout(r, pollMs));
  }
  throw new Error(
    `server did not become ready within ${String(HEALTH_BUDGET_MS)}ms (${url ?? "no listener"}; ${lastFailure}). Log tail:\n${logTail(p)}`,
  );
}

/** Passkeys refuse an IP address, so a server with a name to sign in at is reached by it. */
async function reachedAt(url: string): Promise<string> {
  const found = await fetch(`${url}/.well-known/oauth-authorization-server`, {
    signal: AbortSignal.timeout(5_000),
    headers: { Connection: "close" },
  });
  const issuer = (await found.json()) as { issuer?: unknown };
  if (typeof issuer.issuer !== "string") return url;
  const { protocol, host } = new URL(issuer.issuer);
  return host.startsWith("localhost:") ? `${protocol}//${host}` : url;
}

interface Started {
  child: ChildProcess;
  logStart: number;
  errStart: number;
  ended: () => boolean;
  controlSocket: string;
  authSecret: string;
  picked: boolean;
}

function bindable(port: number, host: string): Promise<boolean> {
  return new Promise((resolveBindable) => {
    const probe = createServer();
    probe.once("error", (error: NodeJS.ErrnoException) =>
      resolveBindable(
        error.code === "EADDRNOTAVAIL" || error.code === "EAFNOSUPPORT",
      ),
    );
    probe.listen(port, host, () => probe.close(() => resolveBindable(true)));
  });
}

async function freePort(): Promise<number> {
  for (let tries = 0; tries < 20; tries++) {
    const port = await new Promise<number>((resolvePort, reject) => {
      const probe = createServer();
      probe.once("error", reject);
      probe.listen(0, "127.0.0.1", () => {
        const address = probe.address();
        probe.close(() => {
          if (address !== null && typeof address === "object")
            resolvePort(address.port);
          else reject(new Error("no port was handed out"));
        });
      });
    });
    if (await bindable(port, "::1")) return port;
  }
  throw new Error("no port was free on both loopback addresses");
}

function readClockOffset(file: string): number {
  if (!existsSync(file)) return 0;
  const offset = Number(readFileSync(file, "utf8").trim());
  return Number.isSafeInteger(offset) && offset > 0 ? offset : 0;
}

async function startServer(args: BootOptions): Promise<Started> {
  const program = serverProgram();
  const p = paths(args.state);
  const existing = readPid(p.pid);
  if (existing !== undefined && (await recordedGroupAlive(existing))) {
    throw new Error(
      `a server is already running from ${args.state} (pid ${String(existing)}); run down first`,
    );
  }
  if (
    existing === undefined &&
    existsSync(resolve(args.state, "control-directory"))
  )
    throw new Error(
      "A control directory exists without its process record; verify the server has stopped before removing it",
    );
  cleanupControlDirectory(args.state);
  sweepSocketRoot();
  mkdirSync(p.blobs, { recursive: true });
  // The folder holds the server's keys and `--state` takes any name, so it ignores itself rather than rely on the root `.gitignore`.
  writeFileSync(resolve(args.state, ".gitignore"), "*\n");

  const named =
    args.port ??
    namedPort(args.env?.MARFA_PORT) ??
    namedPort(process.env.MARFA_PORT);
  const port = named ?? (await freePort());
  const namedSocket = args.env?.MARFA_CONTROL_SOCKET;
  let controlSocket: string;
  let controlDir: string | undefined;
  if (namedSocket === undefined) {
    controlDir = mkdtempSync(resolve(socketRoot(), "c-"));
    chmodSync(controlDir, 0o700);
    controlSocket = resolve(controlDir, "control.sock");
    writeFileSync(resolve(args.state, "control-directory"), controlDir, {
      mode: 0o600,
    });
  } else {
    controlSocket = resolve(namedSocket);
  }
  const retainedEnv = existsSync(p.env)
    ? parseEnvFile(readFileSync(p.env, "utf8"))
    : {};
  const authSecret =
    process.env.MARFA_AUTH_SECRET ??
    retainedEnv.MARFA_FIXTURE_AUTH_SECRET ??
    randomBytes(32).toString("hex");
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    MARFA_PORT: String(port),
    MARFA_LISTEN_HOST: "127.0.0.1",
    MARFA_CONTROL_SOCKET: controlSocket,
    ...(args.controlOnly !== undefined && {
      MARFA_CONTROL_ONLY: String(args.controlOnly),
    }),
    MARFA_AUTH_SECRET: authSecret,
    MARFA_DATABASE_PATH: p.db,
    MARFA_BLOB_PATH: p.blobs,
    MARFA_SIGN_IN_ADDRESS:
      named === undefined ||
      retainedEnv.MARFA_API_URL === `http://localhost:${port}`
        ? `http://localhost:${port}`
        : undefined,
    // Enrichment rewrites file items in the background, which would make exact-property assertions on blobs depend on timing.
    MARFA_ENRICHMENT_ENABLED: process.env.MARFA_ENRICHMENT_ENABLED || "false",
    MARFA_ENRICHMENT_OCR_ENABLED:
      process.env.MARFA_ENRICHMENT_OCR_ENABLED || "false",
    // A probe that starts a link would otherwise start a real one on Marfa Cloud; nothing listens on the discard port.
    MARFA_CLOUD_URL: process.env.MARFA_CLOUD_URL || "http://127.0.0.1:9",
    // Zero, so a fixture can drive the report and the purge as two runs through the housekeeping door. The scheduler's own first sweep, thirty seconds after boot, can purge a fixture's item, so a fixture asks again.
    MARFA_BLOB_CLEANUP_GRACE_SECONDS:
      process.env.MARFA_BLOB_CLEANUP_GRACE_SECONDS || "0",
    MARFA_TEST_TUNING: "interval.blob-replicate=3600000",
    // This literal sits after the spread: pinned, it would overwrite what a limiter fixture asked for and leave both halves of its case passing against a server with no limiter.
    MARFA_RATE_LIMIT_ENABLED: process.env.MARFA_RATE_LIMIT_ENABLED || "false",
    // Webhook fixtures deliver to a receiver on loopback, and the run's object store listens there, which a server refuses by default.
    MARFA_ALLOW_PRIVATE_ADDRESSES:
      process.env.MARFA_ALLOW_PRIVATE_ADDRESSES || "true",
  };
  const hooks = !hookFreeRun();
  env.MARFA_TEST_HOOKS = String(hooks);
  delete env.MARFA_TEST_CLOCK_OFFSET_MS;
  delete env.MARFA_TEST_RELEASE;
  delete env.MARFA_TEST_NO_LOCKS;
  delete env.MARFA_TEST_NETWORK_SHARE;
  delete env.MARFA_TEST_MACOS_ACCESS;
  // A throwaway server reports nothing, whatever the shell sets; the server reads no `OTEL_*` name, so the command-line switch is not passed.
  silenceTelemetry(env);
  delete env.OTEL_SDK_DISABLED;
  if (hooks) env.MARFA_OTEL_RESOURCE_ATTRIBUTES = "deployment.environment=test";
  const defaultTuning = env.MARFA_TEST_TUNING;
  // What the caller names wins over every default above, but for the tuning, which adds to the defaults, and only where hooks are on.
  Object.assign(env, args.env);
  const hooksOn = /^(true|1|yes|on)$/i.test(env.MARFA_TEST_HOOKS ?? "");
  if (
    env.MARFA_SIGN_IN_ADDRESS === "" ||
    (!hooksOn && args.env?.MARFA_SIGN_IN_ADDRESS === undefined)
  )
    delete env.MARFA_SIGN_IN_ADDRESS;
  const tuning = [
    hooksOn ? defaultTuning : undefined,
    args.env?.MARFA_TEST_TUNING,
  ]
    .filter((text) => text)
    .join(",");
  if (tuning === "") delete env.MARFA_TEST_TUNING;
  else env.MARFA_TEST_TUNING = tuning;
  env.MARFA_PORT = String(port);
  // A restart inherits the latest move, never the original boot setting.
  if (hooks && existsSync(p.clock)) {
    env.MARFA_TEST_CLOCK_OFFSET_MS = String(readClockOffset(p.clock));
  }

  rmSync(p.exit, { force: true });
  // Stdout holds the server's JSON log lines and nothing else, which is what `check:statuses` reads.
  const logStart = existsSync(p.log) ? statSync(p.log).size : 0;
  const errStart = existsSync(p.stderr) ? statSync(p.stderr).size : 0;
  const logFd = openSync(p.log, "a");
  const errFd = openSync(p.stderr, "a");
  // The supervisor leads the group and the server joins it, so the group id is still the pid file's; the supervisor adds the server's exit status.
  const child = spawn(process.execPath, [RUN_SERVER, p.exit, program], {
    cwd: args.state,
    env,
    detached: true,
    stdio: ["ignore", logFd, errFd],
  });
  closeSync(logFd);
  closeSync(errFd);
  if (child.pid === undefined) {
    cleanupControlDirectory(args.state);
    throw new Error("failed to spawn the server");
  }
  let ended = false;
  child.once("exit", () => {
    ended = true;
  });
  writeFileSync(p.pid, `${String(child.pid)}\n`);
  if (controlDir !== undefined) {
    writeFileSync(resolve(controlDir, OWNER_FILE), String(child.pid));
  }
  child.unref();
  console.log(
    `[marfa-server] started pid ${String(child.pid)} with requested port ${String(port)}; log at ${p.log}`,
  );
  return {
    child,
    logStart,
    errStart,
    ended: () => ended,
    controlSocket,
    authSecret,
    picked: named === undefined,
  };
}

const PORT_ATTEMPTS = 3;

async function startAndWait(
  args: BootOptions,
): Promise<{ started: Started; url: string }> {
  const p = paths(args.state);
  for (let attempt = 1; ; attempt++) {
    const started = await startServer(args);
    try {
      return { started, url: await waitForHealth(started, p, args.pollMs) };
    } catch (error) {
      const taken =
        started.picked && bootOutput(started, p).includes("EADDRINUSE");
      if (!taken || attempt === PORT_ATTEMPTS) throw error;
      console.log(
        "[marfa-server] the chosen port was taken first; starting on another",
      );
    }
  }
}

export async function bootUnclaimedServer(
  args: BootOptions,
): Promise<{ url: string; controlSocket: string }> {
  const { started, url } = await startAndWait(args);
  return { url, controlSocket: started.controlSocket };
}

export async function bootControlServer(
  args: BootOptions,
): Promise<{ controlSocket: string }> {
  const started = await startServer({ ...args, controlOnly: true });
  const deadline = Date.now() + HEALTH_BUDGET_MS;
  while (Date.now() < deadline) {
    if (started.ended()) {
      throw new Error(
        `Control-only server ended: ${logTail(paths(args.state))}`,
      );
    }
    try {
      const response = await controlRequest(started.controlSocket, "/health");
      if (response.status === 200)
        return { controlSocket: started.controlSocket };
    } catch {
      // The private listener has not started yet.
    }
    await new Promise((resolve) => setTimeout(resolve, HEALTH_POLL_MS));
  }
  throw new Error(
    `Control-only server did not start: ${logTail(paths(args.state))}`,
  );
}

const SIGN_IN_DOOR = "/auth/sign-in";

async function signInOwner(
  url: string,
  retained: string | undefined,
): Promise<string | undefined> {
  try {
    return await authenticateOwner(url, retained, TEST_OWNER);
  } catch (error) {
    if (await signInDoorAbsent(url)) return undefined;
    throw error;
  }
}

async function signInDoorAbsent(url: string): Promise<boolean> {
  const response = await fetch(`${url}${SIGN_IN_DOOR}`, {
    method: "POST",
    redirect: "manual",
    headers: {
      "content-type": "application/x-www-form-urlencoded",
      origin: new URL(url).origin,
    },
    body: "",
  });
  const body = (await response.json().catch(() => undefined)) as
    { error?: { code?: unknown } } | undefined;
  return response.status === 404 && body?.error?.code === "not_found";
}

export async function bootServer(args: BootOptions): Promise<void> {
  const p = paths(args.state);
  const { started, url } = await startAndWait(args);
  const { controlSocket, authSecret } = started;
  const status = await controlRequest(controlSocket, "/_control/setup/status");
  if (status.status !== 200)
    throw new Error(`Claim status answered ${status.status}`);
  const previous = existsSync(p.env)
    ? parseEnvFile(readFileSync(p.env, "utf8"))
    : {};
  let apiKey: string, managementKey: string;
  if (status.body.claimed === true) {
    apiKey = previous.MARFA_API_KEY ?? "";
    managementKey = previous.MARFA_MANAGEMENT_KEY ?? "";
    if (!apiKey || !managementKey)
      throw new Error(
        "Claimed state has no retained ordinary credentials; use a fresh fixture directory",
      );
  } else {
    const claimed = await controlRequest(
      controlSocket,
      "/_control/setup/claim",
      { method: "POST", body: TEST_OWNER },
    );
    if (claimed.status !== 201)
      throw new Error(`Production owner claim answered ${claimed.status}`);
    const working = await controlRequest(controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "conformance",
        source: "conformance",
        permissions: [
          "schema.write",
          "grants.manage",
          "items.purge",
          "keys.mint",
          "config.manage",
          "audit.read",
          "webhooks.manage",
        ],
        type_permissions: { "*": "write" },
        edge_permissions: { "*": "write" },
        extension_permissions: { "*": "write" },
        metadata_permissions: { "*": "write" },
        profile_permissions: { "*": "write" },
      },
    });
    const management = await controlRequest(controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "management",
        source: "management",
        permissions: [
          "schema.write",
          "grants.manage",
          "items.purge",
          "keys.mint",
          "config.manage",
          "audit.read",
          "webhooks.manage",
          "instance.read",
          "instance.maintain",
          "connectors.manage",
          "blobs.manage",
          "backups.manage",
          "sign_ins.manage",
          "keys.manage",
        ],
      },
    });
    if (
      working.status !== 201 ||
      management.status !== 201 ||
      typeof working.body.key !== "string" ||
      typeof management.body.key !== "string"
    )
      throw new Error("Authorised fixture key creation failed");
    apiKey = working.body.key;
    managementKey = management.body.key;
  }
  if (status.body.claimed !== true && hookFreeRun()) {
    // Through the private local process: these settings need no recent sign-in there.
    const set = await controlRequest(controlSocket, "/config", {
      method: "PATCH",
      body: {
        ...MEASURING_SETTINGS,
        ...storedFrom({
          ...process.env,
          MARFA_ALLOW_PRIVATE_ADDRESSES:
            process.env.MARFA_ALLOW_PRIVATE_ADDRESSES || "true",
          ...args.env,
        }),
      },
    });
    if (set.status !== 200) {
      throw new Error(
        `Setting the instance up for measuring answered ${String(set.status)}: ${JSON.stringify(set.body).slice(0, 300)}`,
      );
    }
  }
  const ownerCookie = await signInOwner(url, previous.MARFA_OWNER_COOKIE);
  maskInActions(
    apiKey,
    managementKey,
    ownerCookie ?? "",
    TEST_OWNER.password,
    authSecret,
  );
  if (ownerCookie === undefined) {
    console.log(
      "[marfa-server] the target has no owner sign-in (its sign-in door answered 404 not_found); the env file carries no owner cookie",
    );
  }
  writeFileSync(
    p.env,
    renderEnvFile(
      url,
      {
        apiKey,
        managementKey,
        controlSocket,
        ownerCookie,
        authSecret,
      },
      p.blobs,
      p.statusLogs,
    ),
    { mode: 0o600 },
  );
  console.log(`[marfa-server] claimed and provisioned; env file at ${p.env}`);
}

export async function bootRefused(args: BootOptions): Promise<void> {
  const p = paths(args.state);
  const { child, ended } = await startServer(args);
  const deadline = Date.now() + REFUSAL_BUDGET_MS;
  while (!ended() && Date.now() < deadline) {
    await new Promise((r) => setTimeout(r, HEALTH_POLL_MS));
  }
  if (!ended()) {
    await stopServer(args);
    throw new Error(
      `the server did not end within ${String(REFUSAL_BUDGET_MS)}ms, so the boot was not refused. Log tail:\n${logTail(p)}`,
    );
  }
  child.unref();
  console.log(
    `[marfa-server] the server ended: ${describeExit(p.exit)}; log at ${p.log}`,
  );
}

function cleanupControlDirectory(state: string): void {
  const marker = resolve(state, "control-directory");
  if (!existsSync(marker)) return;
  const directory = readFileSync(marker, "utf8");
  if (
    dirname(directory) !== socketRoot() ||
    !CONTROL_FOLDER_PATTERN.test(basename(directory))
  )
    throw new Error(
      `Fixture control directory marker ${marker} names ${directory}, which is not a control folder in ${socketRoot()}. Delete the marker once the server is confirmed stopped.`,
    );
  const stat = lstatSync(directory, { throwIfNoEntry: false });
  if (stat !== undefined) {
    if (
      !stat.isDirectory() ||
      stat.isSymbolicLink() ||
      stat.uid !== process.getuid?.()
    )
      throw new Error("Fixture control directory ownership is unsafe");
    // The supervisor removes it as the server ends, so it can go while this runs.
    rmSync(directory, { recursive: true, force: true });
  }
  rmSync(marker);
}

export async function stopServer(args: BootOptions): Promise<void> {
  const p = paths(args.state);
  const pid = readPid(p.pid);
  if (pid === undefined) {
    console.log(`[marfa-server] no pid file at ${p.pid}; nothing to stop`);
    return;
  }
  if (!(await recordedGroupAlive(pid))) {
    console.log(`[marfa-server] pid ${String(pid)} is not running`);
    rmSync(p.pid, { force: true });
    cleanupControlDirectory(args.state);
    return;
  }
  // The server was spawned detached, so its pid is its process group; a group gone between the check and the signal is the outcome wanted.
  signalGroup(pid, "SIGTERM");
  if (!(await waitUntilGone(pid, Date.now() + SHUTDOWN_BUDGET_MS))) {
    console.log(
      `[marfa-server] pid ${String(pid)} ignored SIGTERM; sending SIGKILL`,
    );
    signalGroup(pid, "SIGKILL");
    if (!(await waitUntilGone(pid, Date.now() + SHUTDOWN_BUDGET_MS))) {
      throw new Error(`process group ${String(pid)} survived SIGKILL`);
    }
  }
  rmSync(p.pid, { force: true });
  cleanupControlDirectory(args.state);
  console.log(`[marfa-server] stopped pid ${String(pid)}`);
}

/**
 * A stopped server's database outliving its bucket is a second store: a store's id comes from a marker the store holds, so a boot against a database that holds the old store's row mints a second id beside it.
 * Scoped to the paths this script writes, because `garage/` sits inside the directory and may still be running. A `-wal` left beside a removed file is replayed into the next one.
 */
function clearState(state: string): void {
  const p = paths(state);
  for (const path of [
    p.db,
    `${p.db}-wal`,
    `${p.db}-shm`,
    `${p.db}.server-lock`,
    resolve(state, "marfa.settings.key"),
    p.env,
    p.log,
    p.stderr,
    p.clock,
    p.exit,
    p.blobs,
    p.statusLogs,
  ]) {
    rmSync(path, { recursive: true, force: true });
  }
  console.log(`[marfa-server] cleared the state under ${state}`);
}

/** A server can still answer with its pid file removed by hand, and unlinking the database under a live server is the one thing `down` must never do, so the URL is asked before anything is removed. */
async function refuseToClearUnderALiveServer(state: string): Promise<void> {
  const p = paths(state);
  if (!existsSync(p.env)) return;
  const url = parseEnvFile(readFileSync(p.env, "utf8")).MARFA_API_URL;
  if (!url) return;
  let answered = false;
  try {
    const response = await fetch(`${url}/health`, {
      signal: AbortSignal.timeout(1_000),
    });
    answered = response.ok;
  } catch {
    answered = false;
  }
  if (answered) {
    throw new Error(
      `${url} still answers /health and ${p.pid} does not name it, so the state under ${state} is not cleared. Stop that server first.`,
    );
  }
}

export function takeImage(state: string, to: string): void {
  const group = groupOf(state);
  signalGroup(group, "SIGSTOP");
  try {
    cpSync(state, to, {
      recursive: true,
      filter: (source) =>
        !/server\.(pid|log|exit)$/.test(source) &&
        !/\/control-directory$/.test(source) &&
        !/\/owner-session\.json(?:\.lock|\.[^/]+\.tmp)?$/.test(source),
    });
  } finally {
    signalGroup(group, "SIGCONT");
  }
}

function printLog(state: string): void {
  const p = paths(state);
  for (const file of [p.log, p.stderr]) {
    if (existsSync(file)) process.stdout.write(readFileSync(file, "utf8"));
  }
}

function printScratch(state: string): void {
  const folder = resolve(paths(state).blobs, "tmp");
  const files = existsSync(folder)
    ? readdirSync(folder, { withFileTypes: true })
        .filter((entry) => entry.isFile())
        .map((entry) => entry.name)
        .sort()
    : [];
  console.log(JSON.stringify({ files }));
}

async function status(args: Args): Promise<void> {
  const p = paths(args.state);
  const pid = readPid(p.pid);
  const running = pid !== undefined && (await recordedGroupAlive(pid));
  console.log(
    `[marfa-server] ${running ? `running (pid ${String(pid)})` : "not running"}; state at ${args.state}`,
  );
  if (existsSync(p.env)) {
    const env = parseEnvFile(readFileSync(p.env, "utf8"));
    console.log(`[marfa-server] MARFA_API_URL=${env.MARFA_API_URL ?? ""}`);
  }
  process.exitCode = running ? 0 : 1;
}

/** How the old process ended is printed first, because the boot removes its exit record. */
export async function restartServer(
  args: BootOptions,
  signal: StopSignal,
): Promise<void> {
  const ended = await stopWithSignal(args.state, signal, args.pollMs);
  console.log(`[marfa-server] previous exit ${JSON.stringify(ended)}`);
  await bootServer(args);
}

function controlSocketOf(state: string): string {
  const p = paths(state);
  const socket = existsSync(p.env)
    ? parseEnvFile(readFileSync(p.env, "utf8")).MARFA_CONTROL_SOCKET
    : undefined;
  if (!socket) {
    throw new Error(`no server has been booted from ${state}; run up first`);
  }
  return socket;
}

async function hook(
  state: string,
  path: string,
  init: { method?: string; body?: unknown } = {},
): Promise<Record<string, unknown>> {
  let answer;
  try {
    answer = await controlRequest(controlSocketOf(state), path, init);
  } catch (error) {
    throw new Error(
      `the server under ${state} did not answer on its private socket: ${String(error)}`,
    );
  }
  if (answer.status !== 200) {
    const refusal = answer.body.error as { message?: unknown } | undefined;
    throw new Error(
      `${path} answered ${String(answer.status)}${typeof refusal?.message === "string" ? `: ${refusal.message}` : ""}`,
    );
  }
  return answer.body;
}

export async function advanceClock(state: string, ms: number): Promise<void> {
  const moved = await hook(state, "/_control/test/clock", {
    method: "POST",
    body: { advance_ms: ms },
  });
  const offset = moved.offset_ms;
  if (typeof offset !== "number") {
    throw new Error("the clock route answered no offset");
  }
  writeFileSync(paths(state).clock, `${String(offset)}\n`);
  console.log(
    `[marfa-server] clock advanced by ${String(ms)} ms; offset ${String(offset)} ms; now ${String(moved.now)}`,
  );
}

async function setFault(state: string, spec: string): Promise<void> {
  const eq = spec.indexOf("=");
  const name = eq < 0 ? spec : spec.slice(0, eq);
  const arg = eq < 0 ? null : spec.slice(eq + 1);
  await hook(state, "/_control/test/faults", {
    method: "PUT",
    body: { name, arg },
  });
  console.log(`[marfa-server] fault set: ${spec}`);
}

async function clearFault(state: string, name?: string): Promise<void> {
  await hook(
    state,
    `/_control/test/faults${name === undefined ? "" : `?name=${encodeURIComponent(name)}`}`,
    { method: "DELETE" },
  );
  console.log(`[marfa-server] fault cleared: ${name ?? "all"}`);
}

async function listFaults(state: string): Promise<string> {
  return JSON.stringify(await hook(state, "/_control/test/faults"));
}

async function runHooks(args: Args): Promise<void> {
  const [verb, operand] = args.words;
  if (args.command === "clock") {
    if ((verb === "pause" || verb === "resume") && operand === undefined) {
      console.log(
        JSON.stringify(
          await hook(args.state, "/_control/test/clock", {
            method: "POST",
            body: { paused: verb === "pause" },
          }),
        ),
      );
      return;
    }
    const ms = Number(operand);
    if (verb !== "advance" || operand === undefined || !Number.isFinite(ms)) {
      throw new Error("usage: clock [--state <dir>] advance <ms>|pause|resume");
    }
    await advanceClock(args.state, ms);
  } else if (verb === "set" && operand !== undefined) {
    await setFault(args.state, operand);
  } else if (verb === "clear") {
    await clearFault(args.state, operand);
  } else if (verb === "list") {
    console.log(await listFaults(args.state));
  } else {
    throw new Error(
      "usage: fault [--state <dir>] set <name>[=<arg>] | clear [<name>] | list",
    );
  }
}

if (
  process.argv[1] !== undefined &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const args = parseArgs(process.argv.slice(2));
  const boot: BootOptions = {
    state: args.state,
    port: args.port,
    env: args.env,
  };
  try {
    if (args.command === "up") await bootServer(boot);
    else if (args.command === "refused") await bootRefused(boot);
    else if (args.command === "restart") await restartServer(boot, args.signal);
    else if (args.command === "image") {
      if (args.to === undefined) throw new Error("image needs --to <dir>");
      takeImage(args.state, args.to);
      console.log(`[marfa-server] image of ${args.state} in ${args.to}`);
    } else if (args.command === "log") printLog(args.state);
    else if (args.command === "scratch") printScratch(args.state);
    else if (args.command === "clock" || args.command === "fault") {
      await runHooks(args);
    } else if (args.command === "down") {
      await stopServer(args);
      await refuseToClearUnderALiveServer(args.state);
      clearState(args.state);
    } else await status(args);
  } catch (error) {
    console.error(
      `[marfa-server] ${error instanceof Error ? error.message : String(error)}`,
    );
    process.exitCode = 1;
  }
}
