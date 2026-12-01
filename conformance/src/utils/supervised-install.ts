import { createHash } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import {
  appendFileSync,
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer, type ServerResponse } from "node:http";
import { createServer as createSocket, type AddressInfo } from "node:net";
import { join, resolve } from "node:path";
import { expect, onTestFinished } from "vitest";
import { MarfaClient } from "../client/api.js";
import { controlRequest } from "./control-request.js";
import { QUIET_SCHEDULE } from "./moved-clock.js";
import { proofPath, standInProof } from "./release-proof.js";
import { groupAlive, signalGroup, waitUntilGone } from "./server-process.js";
import { TEST_OWNER } from "./target.js";
import { onCleanup, removeTempFolder, tempFolder } from "./temp-folder.js";

/**
 * A native install that `marfa server install` made, run by the real
 * `marfa server run` over copies of this run's `marfa` and `marfa-server`.
 * The fixture is the service manager: `launchctl` and `systemctl` are
 * stand-ins that only record the call, and the fixture starts and restarts
 * `marfa server run` itself. A stand-in for GitHub on loopback serves the
 * newer release, whose programs are shell scripts.
 */

export const OLD_RELEASE = "0.0.0";
export const NEW_RELEASE = "9.9.9";

/**
 * What a start of the new release's server does. `serve` runs this build as
 * the new release, so it can stay up and settle.
 */
export type Behavior =
  | "serve"
  | "hang"
  | "upgrade-hang"
  | `upgrade-then-hang ${number}`
  | `exit ${number}`;

/** A path of the install that its server locks while it runs. */
export type Held = "database" | "blobs" | "socket";

export interface Started {
  /** The exit status once the process has ended, or the signal that ended it. */
  exited: Promise<number | NodeJS.Signals>;
  running(): boolean;
  signal(name: "SIGTERM" | "SIGKILL"): void;
  /** What the process and the server under it wrote to its outputs. */
  said(): string;
}

export interface RunOptions {
  env?: Record<string, string>;
  /** Starts it from a shell under this umask. */
  umask?: string;
}

export interface Supervised {
  /** The folder holding everything of this install. */
  root: string;
  /** The install folder `--dir` names. */
  dir: string;
  home: string;
  programs: string;
  database: string;
  client: MarfaClient;
  /** Where the server answers, and the key `client` sends. */
  apiUrl: string;
  apiKey: string;
  /** Has GitHub's stand-in name `release`, whose files it does not serve, as the newest. */
  announce(release: string): void;
  /** The release check, asked of the stand-in by the server that now runs. */
  check(): Promise<void>;
  /** The service `marfa server install` left running, under the old release. */
  service: Started;
  /** `marfa server run`, as the service manager would start it. */
  run(options?: RunOptions): Started;
  /** Waits until the server answers its health check. */
  healthy(): Promise<void>;
  /**
   * Updates to the stand-in release through `POST /update`, and ends once the
   * running service has exited for the new release to start.
   */
  swap(behavior: Behavior): Promise<void>;
  behave(behavior: Behavior): void;
  /**
   * Makes an item and answers a function that reads it, with a key of its own
   * that may read content.
   */
  itemReader(): Promise<() => Promise<unknown>>;
  /**
   * A server of the install that runs with no `marfa server run` over it. With
   * `holding`, only that one of the install's paths is its own to lock.
   */
  lingeringServer(holding?: Held): Promise<Started>;
  setFault(name: string): Promise<void>;
  waitingAt(name: string): Promise<number>;
  /** A file of the update's record, parsed, or `null` when it is not there. */
  record<T = Record<string, unknown>>(name: string): T | null;
  /** The lines the new release's programs wrote of how they were run. */
  asked(): string[];
  starts(): string[];
  forgetAsked(): void;
  digest(path: string): string;
  /** The digests of the programs as installed, and of the new release's. */
  before: { marfa: string; server: string };
  next: { marfa: string; server: string };
  /** Writes a program of a script's own in the programs folder. */
  replace(name: string, script: string): void;
  /** What `marfa server run` and its server have logged, wherever they log. */
  log(): string;
}

export interface SupervisedOptions {
  /** The folders of `--dir` below the install's root, `i` unless named. */
  dir?: string[];
  /** Added to `marfa.env`, which the server and every question to it read. */
  settings?: Record<string, string>;
  /** The umask `marfa server install` runs under. */
  umask?: string;
}

/** The build of this run that the environment variable `name` names. */
function build(name: "MARFA_DEVICE_BIN" | "MARFA_SERVER_BIN"): string {
  const program = process.env[name];
  if (program === undefined || program === "") {
    throw new Error(`${name} names no program`);
  }
  const path = resolve(program);
  expect(statSync(path).isFile(), `${path} is not a file`).toBe(true);
  return path;
}

function platformName(): string {
  const names: Record<string, string> = {
    "darwin-arm64": "darwin-arm64",
    "linux-x64": "linux-x86_64",
    "linux-arm64": "linux-aarch64",
  };
  const name = names[`${process.platform}-${process.arch}`];
  if (name === undefined) {
    throw new Error(
      `a server swaps its programs on no ${process.platform} ${process.arch} machine`,
    );
  }
  return name;
}

function digest(path: string): string {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

function program(path: string, text: string): void {
  // Removed first: the file may be a hard link to a program still wanted.
  rmSync(path, { force: true });
  writeFileSync(path, text, { mode: 0o755 });
  chmodSync(path, 0o755);
}

function copyProgram(from: string, to: string): void {
  copyFileSync(from, to);
  chmodSync(to, 0o755);
}

async function freePort(): Promise<number> {
  const socket = createSocket();
  await new Promise<void>((done) => socket.listen(0, "127.0.0.1", done));
  const { port } = socket.address() as AddressInfo;
  await new Promise((done) => socket.close(done));
  return port;
}

/** Starts a process in a group of its own, so that all it starts can be ended. */
function start(
  command: string,
  args: string[],
  env: Record<string, string>,
  groups: number[],
): Started {
  const child = spawn(command, args, {
    env,
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const group = child.pid;
  if (group === undefined) throw new Error(`${command} did not start`);
  groups.push(group);
  let output = "";
  for (const stream of [child.stdout, child.stderr]) {
    stream.setEncoding("utf8");
    stream.on("data", (part: string) => (output += part));
  }
  let ended = false;
  const exited = new Promise<number | NodeJS.Signals>((done, failed) => {
    child.once("error", failed);
    child.once("close", (code, signal) => {
      ended = true;
      done(code ?? signal!);
    });
  });
  return {
    exited,
    running: () => !ended,
    signal: (name) => {
      if (!ended) child.kill(name);
    },
    said: () => output,
  };
}

/** Stands in for the service managers: it records each call and loads nothing. */
const LAUNCHCTL = `#!/bin/sh
case "$1" in
print) [ -e "$MARFA_AUTOSTART_ROOT/started" ] || exit 1; echo "	state = running" ;;
bootstrap | kickstart) : > "$MARFA_AUTOSTART_ROOT/started" ;;
bootout) ;;
*) exit 64 ;;
esac
`;

const SYSTEMCTL = `#!/bin/sh
[ "$1" = --user ] && shift
case "$1" in
start | restart) : > "$MARFA_AUTOSTART_ROOT/started" ;;
is-active) [ -e "$MARFA_AUTOSTART_ROOT/started" ] ;;
is-enabled) exit 1 ;;
show) echo 0 ;;
*) exit 0 ;;
esac
`;

/** The releases GitHub's stand-in serves, and the stand-in itself. */
async function github(root: string, newServer: string, newMarfa: string) {
  const source = join(root, "release");
  mkdirSync(source);
  program(join(source, "marfa-server"), newServer);
  program(join(source, "marfa"), newMarfa);
  const archivePath = join(root, "release.tar.gz");
  const packed = spawnSync(
    "tar",
    ["-czf", archivePath, "-C", source, "marfa-server", "marfa"],
    { encoding: "utf8" },
  );
  expect(packed.status, packed.stderr).toBe(0);
  const archive = readFileSync(archivePath);
  const name = `marfa-${NEW_RELEASE}-${platformName()}.tar.gz`;
  const checksums = `${createHash("sha256").update(archive).digest("hex")}  ${name}\n`;
  const downloads = `/withmarfa/marfa/releases/download/v${NEW_RELEASE}`;
  const sums = `marfa-${NEW_RELEASE}-checksums.txt`;

  let origin = "";
  let announced = NEW_RELEASE;
  const send = (response: ServerResponse, status: number, body: unknown) => {
    response.writeHead(status);
    response.end(body);
  };
  const feed = createServer((request, response) => {
    const path = request.url ?? "";
    if (path === "/latest") {
      const at = `/withmarfa/marfa/releases/download/v${announced}`;
      const asset = (file: string, size: number) => {
        const named = file.replace(NEW_RELEASE, announced);
        return {
          name: named,
          browser_download_url: `${origin}${at}/${named}`,
          size,
        };
      };
      send(
        response,
        200,
        JSON.stringify({
          tag_name: `v${announced}`,
          draft: false,
          prerelease: false,
          published_at: "2026-11-16T09:30:00Z",
          assets: [asset(name, archive.length), asset(sums, checksums.length)],
        }),
      );
    } else if (path === proofPath(checksums)) {
      send(
        response,
        200,
        standInProof(NEW_RELEASE, { [sums]: checksums, [name]: archive }),
      );
    } else if (path === `${downloads}/${sums}`) {
      send(response, 200, checksums);
    } else if (path === `${downloads}/${name}`) {
      send(response, 200, archive);
    } else {
      send(response, 404, "");
    }
  });
  await new Promise<void>((done) => feed.listen(0, "127.0.0.1", done));
  origin = `http://127.0.0.1:${(feed.address() as AddressInfo).port}`;
  return {
    latest: `${origin}/latest`,
    announce: (release: string) => {
      announced = release;
    },
    close: () =>
      new Promise<void>((done) => {
        feed.closeAllConnections();
        feed.close(() => done());
      }),
  };
}

/**
 * Installs and starts an instance of the old release. Everything it starts is
 * ended and its folder removed when the test finishes, which fails the test
 * if a process is still running then.
 */
export async function supervised(
  options: SupervisedOptions = {},
): Promise<Supervised> {
  const marfa = build("MARFA_DEVICE_BIN");
  const server = build("MARFA_SERVER_BIN");
  // Under `/tmp`: the server binds its control socket inside the install
  // folder, at a path of at most 100 bytes.
  const root = tempFolder("m-sr-", { parent: "/tmp" });
  const programs = join(root, "bin");
  const home = join(root, "home");
  const state = join(root, "new");
  const tmp = join(root, "tmp");
  const dir = join(root, ...(options.dir ?? ["i"]));
  for (const folder of [programs, join(home, "bin"), state, tmp]) {
    mkdirSync(folder, { recursive: true });
  }
  program(join(home, "bin", "launchctl"), LAUNCHCTL);
  program(join(home, "bin", "systemctl"), SYSTEMCTL);
  program(join(home, "bin", "loginctl"), "#!/bin/sh\necho yes\n");
  program(join(home, "bin", "journalctl"), "#!/bin/sh\nexit 0\n");
  copyProgram(marfa, join(programs, "marfa"));
  copyProgram(server, join(programs, "marfa-server"));
  // Where the stand-in's `serve` finds the build it runs as the new release:
  // beside the programs, which is what makes it one that can settle.
  const serving = join(programs, "new-release-server");
  copyProgram(server, serving);
  const lingering = join(root, "lingering-server");
  copyProgram(server, lingering);

  const database = join(dir, "data", "marfa.db");
  const recordFolder = join(dir, "data", "update");
  const socket = join(dir, "data", "control", "marfa.sock");
  const asked = join(state, "asked");
  const started = join(state, "starts");
  const behaviorFile = join(state, "behavior");

  const port = await freePort();
  const newServer = `#!/bin/sh
record='${recordFolder}'
case "$1" in
--version)
  echo "asked $(cat "$record/pending.json" 2>/dev/null)" >> '${asked}'
  echo 'marfa-server ${NEW_RELEASE}'
  exit 0 ;;
--can-open) exec '${serving}' --can-open "$2" ;;
esac
echo start >> '${started}'
set -- $(cat '${behaviorFile}')
case "$1" in
serve) MARFA_TEST_RELEASE=${NEW_RELEASE} exec '${serving}' ;;
exit) exit "$2" ;;
hang) exec sleep 600 ;;
upgrade-hang)
  echo '"began"' > "$record/upgrade.json"
  exec sleep 600 ;;
upgrade-then-hang)
  echo '"began"' > "$record/upgrade.json"
  sleep "$2"
  echo '"ended"' > "$record/upgrade.json"
  echo upgraded >> '${started}'
  exec sleep 600 ;;
esac
exit 64
`;
  const newMarfa = `#!/bin/sh
case "$*" in
--version) echo 'marfa ${NEW_RELEASE}' ;;
*--check) exit 0 ;;
"server run --dir "*)
  while IFS= read -r line; do
    case "$line" in [A-Z]*=*) export "$line" ;; esac
  done < "$4/marfa.env"
  export MARFA_PORT=${port} MARFA_LISTEN_HOST=127.0.0.1
  export MARFA_DATABASE_PATH="$4/data/marfa.db" MARFA_BLOB_PATH="$4/data/blobs"
  export MARFA_CONTROL_SOCKET="$4/data/control/marfa.sock" MARFA_INSTALL_DIR="$4"
  exec "$(dirname "$0")/marfa-server" ;;
*) exit 64 ;;
esac
`;
  const feed = await github(root, newServer, newMarfa);

  const groups: number[] = [];
  const runs: Started[] = [];
  // For a run that is interrupted before the test finishes.
  onCleanup(() => groups.forEach((group) => signalGroup(group, "SIGKILL")));
  onTestFinished(async () => {
    for (const run of runs) run.signal("SIGTERM");
    const left: number[] = [];
    for (const group of groups) {
      if (!(await waitUntilGone(group, Date.now() + 10_000))) {
        left.push(group);
        signalGroup(group, "SIGKILL");
        await waitUntilGone(group, Date.now() + 10_000);
      }
    }
    await feed.close();
    removeTempFolder(root);
    expect(left, "process groups still running").toEqual([]);
    expect(groups.filter(groupAlive), "process groups not ended").toEqual([]);
    groups.length = 0;
    expect(existsSync(root), `${root} was left behind`).toBe(false);
  });

  // Nothing of the developer's environment reaches what is run here.
  const environment: Record<string, string> = {
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    HOME: home,
    TMPDIR: tmp,
    MARFA_AUTOSTART_ROOT: home,
    MARFA_NO_KEYCHAIN: "1",
  };
  const underUmask = (
    umask: string | undefined,
    args: string[],
  ): [string, string[]] => {
    const command = join(programs, "marfa");
    if (umask === undefined) return [command, args];
    // The folder is the witness that the umask was in force.
    const script = `umask ${umask}; mkdir -p "$0"; exec "$@"`;
    return ["/bin/sh", ["-c", script, join(root, "witness"), command, ...args]];
  };

  const run = ({ env = {}, umask }: RunOptions = {}): Started => {
    const [command, args] = underUmask(umask, ["server", "run", "--dir", dir]);
    const manager = process.platform === "darwin" ? "launchd" : "systemd";
    const made = start(
      command,
      args,
      { ...environment, MARFA_SERVICE: manager, ...env },
      groups,
    );
    runs.push(made);
    return made;
  };
  const healthy = async () => {
    await expect
      .poll(
        () =>
          fetch(`http://127.0.0.1:${port}/health`).then(
            (answer) => answer.status,
            () => 0,
          ),
        { timeout: 60_000, interval: 100 },
      )
      .toBe(200);
  };

  const settings = {
    MARFA_TEST_HOOKS: "true",
    ...QUIET_SCHEDULE,
    ...options.settings,
  };
  const added = Object.entries(settings)
    .map(([name, value]) => `${name}=${value}\n`)
    .join("");
  // A `--dir` below folders of its own is left for the install to make.
  if (options.dir === undefined) {
    mkdirSync(dir, { mode: 0o700 });
    writeFileSync(join(dir, "marfa.env"), added, { mode: 0o600 });
  }

  const [command, args] = underUmask(options.umask, [
    "server",
    "install",
    "--dir",
    dir,
    "--access",
    "local",
    "--port",
    String(port),
    "--no-autostart",
    "--yes",
    "--wait-seconds",
    "60",
    "--json",
  ]);
  const install = start(command, args, environment, groups);
  await expect
    .poll(() => existsSync(join(home, "started")) || !install.running(), {
      timeout: 60_000,
      interval: 50,
    })
    .toBe(true);
  expect(install.running(), install.said()).toBe(true);
  if (options.dir !== undefined) {
    // What `install` wrote, with the settings a test server needs added.
    appendFileSync(join(dir, "marfa.env"), added);
  }
  const service = run();
  expect(await install.exited, install.said() + service.said()).toBe(0);

  const claimed = await controlRequest(socket, "/_control/setup/claim", {
    method: "POST",
    body: TEST_OWNER,
  });
  expect(claimed.status, JSON.stringify(claimed.body)).toBe(201);
  const set = await controlRequest(socket, "/config", {
    method: "PATCH",
    body: {
      rate_limit_enabled: false,
      enrichment_enabled: false,
      enrichment_ocr_enabled: false,
    },
  });
  expect(set.status, JSON.stringify(set.body)).toBe(200);
  const key = await controlRequest(socket, "/keys", {
    method: "POST",
    body: {
      label: "management",
      source: "management",
      permissions: ["instance.read", "instance.maintain", "audit.read"],
    },
  });
  expect(key.status, JSON.stringify(key.body)).toBe(201);
  const client = new MarfaClient({
    baseUrl: `http://127.0.0.1:${port}`,
    apiKey: key.body.key as string,
  });

  const fault = (init: Parameters<typeof controlRequest>[2]) =>
    controlRequest(socket, "/_control/test/faults", init);
  const setFault = async (spec: string) => {
    const equals = spec.indexOf("=");
    const answer = await fault({
      method: "PUT",
      body: {
        name: equals < 0 ? spec : spec.slice(0, equals),
        arg: equals < 0 ? null : spec.slice(equals + 1),
      },
    });
    expect(answer.status, JSON.stringify(answer.body)).toBe(200);
  };

  const linesOf = (path: string) =>
    existsSync(path)
      ? readFileSync(path, "utf8")
          .split("\n")
          .filter((line) => line !== "")
      : [];
  const behave = (behavior: Behavior) =>
    writeFileSync(behaviorFile, `${behavior}\n`);
  const check = async () => {
    await setFault(`release-feed=${feed.latest}`);
    await setFault("release-proof=stand-in");
    const checked = await client.runHousekeeping("release-check");
    expect(checked.status, JSON.stringify(checked.error)).toBe(200);
  };

  const nextDigest = {
    marfa: createHash("sha256").update(newMarfa).digest("hex"),
    server: createHash("sha256").update(newServer).digest("hex"),
  };
  const before = {
    marfa: digest(join(programs, "marfa")),
    server: digest(join(programs, "marfa-server")),
  };

  return {
    root,
    dir,
    home,
    programs,
    database,
    client,
    apiUrl: `http://127.0.0.1:${port}`,
    apiKey: key.body.key as string,
    announce: feed.announce,
    check,
    service,
    run,
    healthy,
    behave,
    setFault,
    digest,
    before,
    next: nextDigest,
    async swap(behavior) {
      behave(behavior);
      await check();
      const read = await client.getUpdate();
      expect(read.data.method, JSON.stringify(read.data)).toBe("server");
      expect(read.data.latest?.release).toBe(NEW_RELEASE);
      const begun = await client.startUpdate();
      expect(begun.status, JSON.stringify(begun.error)).toBe(202);
      expect(await service.exited, service.said()).toBe(75);
      expect(digest(join(programs, "marfa-server"))).toBe(nextDigest.server);
      expect(digest(join(programs, ".marfa.next"))).toBe(nextDigest.marfa);
      expect(digest(join(programs, "marfa"))).toBe(before.marfa);
      // The swap's own questions to the new programs are not a start's.
      rmSync(asked, { force: true });
    },
    async itemReader() {
      const made = await controlRequest(socket, "/keys", {
        method: "POST",
        body: {
          label: "content",
          source: "content",
          type_permissions: { "core.note": "write" },
        },
      });
      expect(made.status, JSON.stringify(made.body)).toBe(201);
      const content = new MarfaClient({
        baseUrl: `http://127.0.0.1:${port}`,
        apiKey: made.body.key as string,
      });
      const item = await content.createItem({
        type: "core.note",
        properties: { title: "held", body: "held" },
      });
      expect(item.status, JSON.stringify(item.error)).toBe(201);
      return () => content.getItem(item.data.item.id).catch(() => undefined);
    },
    async lingeringServer(holding) {
      const aside = join(root, `aside-${holding ?? "none"}`);
      mkdirSync(aside, { recursive: true, mode: 0o700 });
      const path = (name: Held, own: string, other: string) =>
        holding === undefined || holding === name ? own : join(aside, other);
      const env = Object.fromEntries(
        readFileSync(join(dir, "marfa.env"), "utf8")
          .split("\n")
          .filter((line) => /^[A-Z_]+=/.test(line))
          .map((line) => {
            const equals = line.indexOf("=");
            return [line.slice(0, equals), line.slice(equals + 1)];
          }),
      );
      const made = start(
        lingering,
        [],
        {
          ...environment,
          ...env,
          MARFA_PORT: String(port),
          MARFA_LISTEN_HOST: "127.0.0.1",
          MARFA_DATABASE_PATH: path("database", database, "marfa.db"),
          MARFA_BLOB_PATH: path("blobs", join(dir, "data", "blobs"), "blobs"),
          MARFA_CONTROL_SOCKET: path("socket", socket, "s.sock"),
        },
        groups,
      );
      runs.push(made);
      await healthy();
      return made;
    },
    async waitingAt(name) {
      const listed = await fault({});
      const faults = listed.body.faults as { name: string; waiting: number }[];
      return faults.find((armed) => armed.name === name)?.waiting ?? 0;
    },
    record<T>(name: string): T | null {
      const path = join(recordFolder, name);
      return existsSync(path)
        ? (JSON.parse(readFileSync(path, "utf8")) as T)
        : null;
    },
    asked: () => linesOf(asked),
    starts: () => linesOf(started),
    forgetAsked: () => {
      rmSync(asked, { force: true });
      rmSync(started, { force: true });
    },
    replace(name, script) {
      program(join(programs, name), script);
    },
    log() {
      const file = join(home, "Library", "Logs", "Marfa", "marfa.log");
      const kept = existsSync(file) ? readFileSync(file, "utf8") : "";
      return kept + runs.map((made) => made.said()).join("");
    },
  };
}
