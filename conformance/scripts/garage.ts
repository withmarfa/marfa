/**
 * Boot a single-node Garage as the object store the suite attaches to the server, and write the `MARFA_OBJECT_STORE_*` values that name it.
 *   tsx scripts/garage.ts up [--state <dir>] [--port <n>]
 *   tsx scripts/garage.ts down [--state <dir>]
 */
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { type AddressInfo, createServer } from "node:net";
import { resolve } from "node:path";
import { maskInActions } from "../src/utils/target.js";

const READY_BUDGET_MS = 30_000;
const POLL_MS = 250;
const SHUTDOWN_BUDGET_MS = 10_000;
const BUCKET = "marfa";
const KEY_NAME = "marfa-conformance";

interface Args {
  command: "up" | "down";
  state: string;
  port?: number;
}

function parseArgs(argv: string[]): Args {
  const [command, ...rest] = argv;
  if (command !== "up" && command !== "down") {
    throw new Error(
      "usage: garage.ts up [--state <dir>] [--port <n>] | down [--state <dir>]",
    );
  }
  const args: Args = { command, state: resolve(".marfa-state", "garage") };
  for (let i = 0; i < rest.length; i++) {
    const arg = rest[i];
    if (arg === "--state") {
      args.state = resolve(rest[++i] ?? "");
    } else if (arg === "--port") {
      args.port = Number(rest[++i]);
      if (!Number.isInteger(args.port) || args.port <= 0) {
        throw new Error("--port needs a positive integer");
      }
    } else {
      throw new Error(`unexpected argument: ${arg ?? ""}`);
    }
  }
  return args;
}

function paths(state: string) {
  return {
    config: resolve(state, "garage.toml"),
    meta: resolve(state, "meta"),
    data: resolve(state, "data"),
    log: resolve(state, "garage.log"),
    pid: resolve(state, "garage.pid"),
    env: resolve(state, "garage.env"),
  };
}

/** The ports asked for, with a free one for each `0`. Every probe stays open until all are chosen, so no two are the same. */
async function claimPorts(wanted: number[]): Promise<number[]> {
  const probes = wanted.map(() => createServer());
  try {
    return await Promise.all(
      probes.map(
        (probe, i) =>
          new Promise<number>((resolvePort, reject) => {
            probe.once("error", reject);
            probe.listen(wanted[i], "127.0.0.1", () => {
              resolvePort((probe.address() as AddressInfo).port);
            });
          }),
      ),
    );
  } finally {
    await Promise.all(
      probes.map((probe) => new Promise((closed) => probe.close(closed))),
    );
  }
}

function requireGarage(): void {
  const probe = spawnSync("garage", ["--version"], { stdio: "pipe" });
  if (probe.status !== 0) {
    throw new Error(
      "garage is not on the path; install it with `brew install garage`, or a release binary from garagehq.deuxfleurs.fr",
    );
  }
}

function garage(config: string, args: string[]): string {
  const run = spawnSync("garage", ["-c", config, ...args], {
    stdio: "pipe",
    encoding: "utf8",
  });
  if (run.status !== 0) {
    throw new Error(
      `garage ${args.join(" ")} failed: ${run.stderr || run.stdout}`,
    );
  }
  return run.stdout;
}

function readPid(path: string): number | undefined {
  if (!existsSync(path)) return undefined;
  const pid = Number(readFileSync(path, "utf8").trim());
  return Number.isInteger(pid) && pid > 0 ? pid : undefined;
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function waitForNode(config: string): Promise<void> {
  const deadline = Date.now() + READY_BUDGET_MS;
  while (Date.now() < deadline) {
    const probe = spawnSync("garage", ["-c", config, "status"], {
      stdio: "pipe",
    });
    if (probe.status === 0) return;
    await new Promise((r) => setTimeout(r, POLL_MS));
  }
  throw new Error("garage did not answer its status call in time");
}

/** Garage keeps running, and answers `status`, when its S3 API could not start. */
async function waitForS3(port: number, log: string): Promise<void> {
  const deadline = Date.now() + READY_BUDGET_MS;
  while (Date.now() < deadline) {
    try {
      const answer = await fetch(`http://127.0.0.1:${String(port)}/`, {
        signal: AbortSignal.timeout(POLL_MS * 4),
      });
      await answer.body?.cancel();
      return;
    } catch {
      await new Promise((r) => setTimeout(r, POLL_MS));
    }
  }
  throw new Error(
    `garage's S3 API did not answer on port ${String(port)} in time; the start of its log:\n${readFileSync(log, "utf8").slice(0, 4000)}`,
  );
}

async function up(args: Args): Promise<void> {
  requireGarage();
  const p = paths(args.state);
  const existing = readPid(p.pid);
  if (existing !== undefined && alive(existing)) {
    throw new Error(
      `a garage node is already running from ${args.state} (pid ${String(existing)}); run down first`,
    );
  }
  rmSync(args.state, { recursive: true, force: true });
  mkdirSync(p.meta, { recursive: true });
  mkdirSync(p.data, { recursive: true });
  writeFileSync(resolve(args.state, ".gitignore"), "*\n");

  const [s3Port, rpcPort, adminPort] = await claimPorts([args.port ?? 0, 0, 0]);
  writeFileSync(
    p.config,
    [
      `metadata_dir = "${p.meta}"`,
      `data_dir = "${p.data}"`,
      'db_engine = "sqlite"',
      "replication_factor = 1",
      `rpc_bind_addr = "127.0.0.1:${String(rpcPort)}"`,
      `rpc_public_addr = "127.0.0.1:${String(rpcPort)}"`,
      `rpc_secret = "${randomBytes(32).toString("hex")}"`,
      "",
      "[s3_api]",
      's3_region = "garage"',
      `api_bind_addr = "127.0.0.1:${String(s3Port)}"`,
      'root_domain = ".s3.garage.localhost"',
      "",
      "[admin]",
      `api_bind_addr = "127.0.0.1:${String(adminPort)}"`,
      `admin_token = "${randomBytes(32).toString("base64")}"`,
      "",
    ].join("\n"),
  );

  const logFd = openSync(p.log, "a");
  const child = spawn("garage", ["-c", p.config, "server"], {
    detached: true,
    stdio: ["ignore", logFd, logFd],
  });
  if (child.pid === undefined) throw new Error("failed to spawn garage");
  writeFileSync(p.pid, `${String(child.pid)}\n`);
  child.unref();
  console.log(
    `[garage] started pid ${String(child.pid)} on 127.0.0.1:${String(s3Port)}; log at ${p.log}`,
  );

  await waitForNode(p.config);
  await waitForS3(s3Port, p.log);

  const status = garage(p.config, ["status"]);
  const node = /^([0-9a-f]{16})\s/m.exec(status)?.[1];
  if (!node) throw new Error(`garage status named no node:\n${status}`);
  garage(p.config, ["layout", "assign", "-z", "dc1", "-c", "1G", node]);
  garage(p.config, ["layout", "apply", "--version", "1"]);

  garage(p.config, ["bucket", "create", BUCKET]);
  const created = garage(p.config, ["key", "create", KEY_NAME]);
  const keyId = /^Key ID:\s+(\S+)/m.exec(created)?.[1];
  const secret = /^Secret key:\s+(\S+)/m.exec(created)?.[1];
  if (!keyId || !secret) {
    throw new Error("garage key create printed no key id and secret");
  }
  maskInActions(keyId, secret);
  garage(p.config, [
    "bucket",
    "allow",
    "--read",
    "--write",
    "--owner",
    BUCKET,
    "--key",
    KEY_NAME,
  ]);

  const env = [
    `MARFA_OBJECT_STORE_BUCKET=${BUCKET}`,
    "MARFA_OBJECT_STORE_REGION=garage",
    `MARFA_OBJECT_STORE_ENDPOINT=http://127.0.0.1:${String(s3Port)}`,
    `MARFA_OBJECT_STORE_ACCESS_KEY_ID=${keyId}`,
    `MARFA_OBJECT_STORE_SECRET_ACCESS_KEY=${secret}`,
    "MARFA_OBJECT_STORE_PATH_STYLE=true",
    "MARFA_OBJECT_STORE_PREFIX=blobs",
    "",
  ].join("\n");
  writeFileSync(p.env, env);
  if (process.env.GITHUB_ENV) {
    appendFileSync(process.env.GITHUB_ENV, env);
  }
  console.log(`[garage] bucket ${BUCKET} ready; env file at ${p.env}`);
}

async function down(args: Args): Promise<void> {
  const p = paths(args.state);
  const pid = readPid(p.pid);
  if (pid !== undefined && alive(pid)) {
    process.kill(-pid, "SIGTERM");
    const deadline = Date.now() + SHUTDOWN_BUDGET_MS;
    while (alive(pid) && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 200));
    }
    if (alive(pid)) process.kill(-pid, "SIGKILL");
    console.log(`[garage] stopped pid ${String(pid)}`);
  } else {
    console.log("[garage] not running");
  }
  rmSync(args.state, { recursive: true, force: true });
}

const args = parseArgs(process.argv.slice(2));
if (args.command === "up") await up(args);
else await down(args);
