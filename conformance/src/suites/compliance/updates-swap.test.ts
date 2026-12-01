import { createHash, randomUUID } from "node:crypto";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  closeSync,
  openSync,
  readFileSync,
  readSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { join, resolve as resolvePath } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import { QUIET_SCHEDULE } from "../../utils/moved-clock.js";
import {
  proofPath,
  releaseClaims,
  standInProof,
} from "../../utils/release-proof.js";
import { tempFolder } from "../../utils/temp-folder.js";

/**
 * The swap of a server installed as a service. Each case boots a copy of the
 * run's server from a folder of its own, beside a stand-in `marfa`, with the
 * environment `marfa server run` gives a service. A stand-in for GitHub, which a
 * `release-feed` fault names, serves the release answer, an archive of
 * stand-in programs, the checksum file and their proof of origin, so nothing
 * is fetched from the network. The proof is a stand-in's, which the
 * `release-proof` fault has the server read; one case leaves that fault out and
 * serves the proof GitHub holds for a published release. The settle and the put-back belong to `marfa server run`, which no
 * case here starts, so they are not asserted here.
 */

const RELEASE = "9.9.9";
const OLD_VERSION = "0.0.0";
const PROGRAMS = ["marfa-server", "marfa"] as const;
const LOCK = ".marfa-update.lock";

type Program = (typeof PROGRAMS)[number];

/** What a stand-in release does when the server asks it a question. */
interface Behavior {
  /** What `marfa-server --version` and `marfa --version` print after the name. */
  serverReports: string;
  marfaReports: string;
  /** Whether the new `marfa` accepts `server run --dir <dir> --check`. */
  marfaChecks: boolean;
  /** What `marfa-server --can-open` does. */
  canOpen: "accepts" | "refuses";
  /** The program whose `--version` exits 1, as one that will not run here does. */
  versionFails?: Program;
}

const GOOD: Behavior = {
  serverReports: RELEASE,
  marfaReports: RELEASE,
  marfaChecks: true,
  canOpen: "accepts",
};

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

/** A stand-in program, a shell script that records how it was run in `log`. */
function script(name: Program, behavior: Behavior, log: string): string {
  const reports =
    name === "marfa" ? behavior.marfaReports : behavior.serverReports;
  const lines = [
    "#!/bin/sh",
    `echo "${name} $*" >> '${log}'`,
    'case "$1" in',
    behavior.versionFails === name
      ? `--version) echo '${name} will not run here' >&2; exit 1;;`
      : `--version) echo '${name} ${reports}'; exit 0;;`,
  ];
  if (name === "marfa-server") {
    lines.push(
      behavior.canOpen === "accepts"
        ? `--can-open) echo '{"schema":1,"standing":"current"}'; exit 0;;`
        : `--can-open) echo 'this release will not open the database' >&2; exit 78;;`,
    );
  } else {
    lines.push(
      behavior.marfaChecks
        ? "server) exit 0;;"
        : "server) echo 'this marfa will not run the install' >&2; exit 1;;",
    );
  }
  lines.push("*) exit 64;;", "esac", "");
  return lines.join("\n");
}

interface Made {
  archive: Buffer;
  checksums: string;
  /** What the new stand-in programs hold, by name. */
  programs: Record<Program, Buffer>;
}

/** The archive and checksum file of a release, as GitHub would serve them. */
function makeRelease(behavior: Behavior, log: string): Made {
  const source = tempFolder("marfa-release-");
  const programs = {} as Record<Program, Buffer>;
  for (const name of PROGRAMS) {
    const text = script(name, behavior, log);
    writeFileSync(join(source, name), text, { mode: 0o755 });
    programs[name] = Buffer.from(text);
  }
  const archivePath = join(source, "release.tar.gz");
  const packed = spawnSync(
    "tar",
    ["-czf", archivePath, "-C", source, ...PROGRAMS],
    { encoding: "utf8" },
  );
  expect(packed.status, packed.stderr).toBe(0);
  const archive = readFileSync(archivePath);
  const hash = createHash("sha256").update(archive).digest("hex");
  return {
    archive,
    checksums: `${hash}  marfa-${RELEASE}-${platformName()}.tar.gz\n`,
    programs,
  };
}

/** A stand-in's proof of `made`'s archive beside the checksum file `checksums`. */
function proofOf(
  made: Made,
  checksums: string = made.checksums,
  claims: Record<string, string> = releaseClaims(RELEASE),
): string {
  return standInProof(
    RELEASE,
    {
      [`marfa-${RELEASE}-checksums.txt`]: checksums,
      [`marfa-${RELEASE}-${platformName()}.tar.gz`]: made.archive,
    },
    claims,
  );
}

/** What the stand-in for GitHub serves, and how. */
interface Plan {
  made: Made;
  /** The checksum file's text, which a case may spoil. */
  checksums: string;
  /** The size the release answer gives the archive. */
  declared: number;
  archiveStatus: number;
  /** Answers the archive's request with a redirect to this path or address. */
  archiveRedirect?: string;
  /** Holds the archive's answer until this settles. */
  hold?: Promise<void>;
  /** The release the answer names as the newest, when it is not the one the archive holds. */
  announce?: string;
  /**
   * Answers every request for a proof with this, in place of a proof that names
   * the served checksum file and the archive as made.
   */
  proof?: { status: number; body: string; location?: string };
  /** Other paths served, such as a published release's files. */
  files?: Record<string, string | Buffer>;
}

let feed: Server;
let plan: Plan;
/** Every request the stand-in has had, in order, with the path asked. */
let paths: string[] = [];
let archiveSeen: (() => void) | undefined;

/** The host the stand-in is named by in the addresses its release gives. */
let host = "127.0.0.1";

function origin(): string {
  const { port } = feed.address() as AddressInfo;
  return `http://${host}:${port}`;
}

const DOWNLOADS = `/withmarfa/marfa/releases/download/v${RELEASE}`;

function archiveName(platform = platformName(), version = RELEASE): string {
  return `marfa-${version}-${platform}.tar.gz`;
}

function latest(): string {
  const version = plan.announce ?? RELEASE;
  const downloads = `/withmarfa/marfa/releases/download/v${version}`;
  const platforms = ["linux-x86_64", "darwin-arm64", "linux-aarch64"];
  return JSON.stringify({
    tag_name: `v${version}`,
    draft: false,
    prerelease: false,
    published_at: "2026-11-16T09:30:00Z",
    assets: [
      ...platforms.map((platform) => ({
        name: archiveName(platform, version),
        browser_download_url: `${origin()}${downloads}/${archiveName(platform, version)}`,
        size: plan.declared,
      })),
      {
        name: `marfa-${version}-checksums.txt`,
        browser_download_url: `${origin()}${downloads}/marfa-${version}-checksums.txt`,
        size: plan.checksums.length,
      },
    ],
  });
}

async function answer(path: string, response: ServerResponse): Promise<void> {
  const send = (status: number, body: string | Buffer, type: string) => {
    response.writeHead(status, { "content-type": type });
    response.end(body);
  };
  if (path === "/latest") {
    send(200, latest(), "application/json");
  } else if (plan.files?.[path] !== undefined) {
    send(200, plan.files[path], "application/octet-stream");
  } else if (path.startsWith("/repos/withmarfa/marfa/attestations/")) {
    const proof =
      plan.proof ??
      (path === proofPath(plan.checksums)
        ? { status: 200, body: proofOf(plan.made, plan.checksums) }
        : { status: 404, body: "" });
    if (proof.location === undefined) {
      send(proof.status, proof.body, "application/json");
    } else {
      response.writeHead(proof.status, { location: proof.location });
      response.end();
    }
  } else if (path === `${DOWNLOADS}/marfa-${RELEASE}-checksums.txt`) {
    send(200, plan.checksums, "text/plain");
  } else if (path === `${DOWNLOADS}/${archiveName()}`) {
    archiveSeen?.();
    await plan.hold;
    if (plan.archiveRedirect !== undefined) {
      response.writeHead(302, { location: plan.archiveRedirect });
      response.end();
    } else if (plan.archiveStatus !== 200) {
      send(plan.archiveStatus, "", "text/plain");
    } else {
      send(200, plan.made.archive, "application/octet-stream");
    }
  } else if (path === "/moved/archive") {
    send(200, plan.made.archive, "application/octet-stream");
  } else {
    send(404, "", "text/plain");
  }
}

beforeAll(async () => {
  feed = createServer((request, response) => {
    const path = request.url ?? "";
    paths.push(path);
    void answer(path, response);
  });
  await new Promise<void>((resolve) => feed.listen(0, "127.0.0.1", resolve));
});

afterAll(async () => {
  await new Promise((resolve) => feed?.close(resolve));
});

/** The server program of this run, which each case copies. */
function runsServer(): string {
  const program = process.env.MARFA_SERVER_BIN;
  if (program === undefined || program === "") {
    throw new Error("MARFA_SERVER_BIN names no server");
  }
  const path = resolvePath(program);
  expect(statSync(path).isFile(), `${path} is not a file`).toBe(true);
  return path;
}

interface Installed {
  server: FreshServer;
  operator: MarfaClient;
  /** The folder holding the programs. */
  programs: string;
  installDir: string;
  /** The sha256 of what the programs held before any update. */
  before: Record<Program, string>;
  /** Where each stand-in program records how it was run. */
  log: string;
  /** How each stand-in program was run, one line per run. */
  runs(): string[];
}

const stopped: FreshServer[] = [];

afterAll(async () => {
  await Promise.all(stopped.map((server) => server.stop()));
}, FRESH_SERVER_TIMEOUT_MS);

/** Hashes a file a chunk at a time, so a server program is never held whole. */
function digest(path: string): string {
  const hash = createHash("sha256");
  const chunk = Buffer.allocUnsafe(1 << 20);
  const fd = openSync(path, "r");
  try {
    for (let n; (n = readSync(fd, chunk, 0, chunk.length, null)) > 0;) {
      hash.update(chunk.subarray(0, n));
    }
  } finally {
    closeSync(fd);
  }
  return hash.digest("hex");
}

/** A server run from a copy of this run's own, as a service `marfa server run` supervises. */
async function installed(
  label: string,
  proof: "stand-in" | "sigstore" = "stand-in",
): Promise<Installed> {
  const programs = tempFolder("marfa-programs-");
  const installDir = tempFolder("marfa-install-");
  const log = join(tempFolder("marfa-runs-"), "runs.log");
  writeFileSync(log, "");
  const copy = join(programs, "marfa-server");
  copyFileSync(runsServer(), copy);
  chmodSync(copy, 0o755);
  const old: Behavior = {
    ...GOOD,
    serverReports: OLD_VERSION,
    marfaReports: OLD_VERSION,
  };
  const marfa = script("marfa", old, log);
  writeFileSync(join(programs, "marfa"), marfa, { mode: 0o755 });
  const server = await bootFreshServer(
    label,
    {
      ...QUIET_SCHEDULE,
      MARFA_SERVICE: "launchd",
      MARFA_INSTALL_DIR: installDir,
    },
    copy,
  );
  stopped.push(server);
  const operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  const { port } = feed.address() as AddressInfo;
  await server.setFault(`release-feed=http://127.0.0.1:${port}/latest`);
  if (proof === "stand-in") {
    await server.setFault("release-proof=stand-in");
  }
  return {
    server,
    operator,
    programs,
    installDir,
    before: {
      "marfa-server": digest(copy),
      marfa: digest(join(programs, "marfa")),
    },
    log,
    runs: () =>
      readFileSync(log, "utf8")
        .split("\n")
        .filter((line) => line !== ""),
  };
}

/** Serves `behavior`'s release and has the server find it. */
async function offer(
  install: Installed,
  behavior: Behavior = GOOD,
  change: Partial<Plan> = {},
): Promise<void> {
  const made = makeRelease(behavior, install.log);
  plan = {
    made,
    checksums: made.checksums,
    declared: made.archive.length,
    archiveStatus: 200,
    ...change,
  };
  const run = await install.operator.runHousekeeping("release-check");
  expect(run.status, JSON.stringify(run.error)).toBe(200);
  const read = await install.operator.getUpdate();
  expect(read.data.latest?.release, JSON.stringify(read.data)).toBe(
    plan.announce ?? RELEASE,
  );
  expect(read.data.available).toBe(true);
  expect(read.data.method).toBe("server");
}

/** The checksum file naming a hash that is not the archive's. */
function spoiled(): string {
  return `${"0".repeat(64)}  ${archiveName()}\n`;
}

/** The programs folder holds the two programs as they were and nothing the update left. */
function expectUnchanged(install: Installed, what: string): void {
  const names = readdirSync(install.programs)
    .filter((name) => name !== LOCK)
    .sort();
  expect(names, what).toEqual(["marfa", "marfa-server"]);
  for (const name of PROGRAMS) {
    expect(digest(join(install.programs, name)), `${name}: ${what}`).toBe(
      install.before[name],
    );
  }
}

/** The last update, once one that ended after `previous` has settled. */
async function endedAfter(
  install: Installed,
  previous: string | null,
): Promise<NonNullable<UpdateLast>> {
  await expect
    .poll(
      async () => {
        const { progress, last } = (await install.operator.getUpdate()).data;
        return progress.state === "idle" && last?.finished_at !== previous
          ? last
          : null;
      },
      { timeout: 60_000, interval: 100 },
    )
    .not.toBeNull();
  const { last } = (await install.operator.getUpdate()).data;
  expect(last, "the update ended").not.toBeNull();
  return last!;
}

type UpdateLast = Awaited<ReturnType<MarfaClient["getUpdate"]>>["data"]["last"];

async function finishedAt(install: Installed): Promise<string | null> {
  return (await install.operator.getUpdate()).data.last?.finished_at ?? null;
}

/** Starts the update and waits for it to end, which only a failed one does while the server runs. */
async function endsFailed(install: Installed): Promise<{
  outcome: string;
  release: string;
  reason: string | null;
  finished_at: string;
}> {
  const previous = await finishedAt(install);
  const started = await install.operator.startUpdate();
  expect(started.status, JSON.stringify(started.error)).toBe(202);
  const last = await endedAfter(install, previous);
  expect(last.outcome, JSON.stringify(last)).toBe("failed");
  expect(last.release).toBe(RELEASE);
  return last;
}

/** Holds the archive's answer until `release` is called, and says when it was asked for. */
function holdArchive(): { release: () => void; asked: Promise<void> } {
  let release!: () => void;
  const hold = new Promise<void>((resolve) => {
    release = resolve;
  });
  const asked = new Promise<void>((resolve) => {
    archiveSeen = resolve;
  });
  plan.hold = hold;
  return { release, asked };
}

function archiveRequests(): number {
  return paths.filter((path) => path === `${DOWNLOADS}/${archiveName()}`)
    .length;
}

async function started(operator: MarfaClient): Promise<number> {
  const listed = await operator.listAudit({
    action: "instance.update.started",
  });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.length;
}

let shared: Promise<Installed> | undefined;
/**
 * The server the cases that leave the programs as they were share. A case that
 * swapped by mistake, or a failed one a retry follows, leaves it ended, so a
 * server that no longer answers is replaced.
 */
async function failing(): Promise<Installed> {
  if (shared !== undefined) {
    const install = await shared.catch(() => undefined);
    const up =
      install !== undefined &&
      (await fetch(`${install.server.apiUrl}/health`).then(
        (answer) => answer.ok,
        () => false,
      ));
    if (up) {
      // A failed case before a retry may leave its update still running.
      await expect
        .poll(
          async () => (await install.operator.getUpdate()).data.progress.state,
          { timeout: 60_000, interval: 100 },
        )
        .toBe("idle");
      return install;
    }
  }
  shared = installed("updates-swap-failing");
  return shared;
}

it(
  "swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it",
  async () => {
    const install = await installed("updates-swap");
    paths = [];
    await offer(install);
    const running = (await install.operator.getUpdate()).data.release;
    const held = holdArchive();
    const before = await started(install.operator);

    const begun = await install.operator.startUpdate();
    expect(begun.status, JSON.stringify(begun.error)).toBe(202);
    await held.asked;
    const during = await install.operator.getUpdate();
    expect(during.data.progress).toEqual({
      state: "fetching",
      release: RELEASE,
    });
    const entries = await install.operator.listAudit({
      action: "instance.update.started",
    });
    expect(entries.data.data.length).toBe(before + 1);
    expect(entries.data.data[0]?.details).toMatchObject({
      from: running,
      to: RELEASE,
    });
    held.release();

    const exit = await install.server.exit();
    expect(exit.code).toBe(75);

    const made = plan.made;
    const sha = (bytes: Buffer): string =>
      createHash("sha256").update(bytes).digest("hex");
    const holds = (name: string, hash: string): boolean =>
      digest(join(install.programs, name)) === hash;
    expect(holds("marfa-server", sha(made.programs["marfa-server"]))).toBe(
      true,
    );
    expect(
      holds(".marfa-server.previous", install.before["marfa-server"]),
    ).toBe(true);
    expect(holds(".marfa.next", sha(made.programs.marfa))).toBe(true);
    expect(holds("marfa", install.before.marfa)).toBe(true);
    expect(
      readdirSync(install.programs).filter((name) =>
        name.startsWith(".marfa-update-"),
      ),
    ).toEqual([]);

    // Each check ran on the new programs.
    const runs = install.runs();
    expect(runs).toContain(`marfa-server --version`);
    expect(runs).toContain(`marfa --version`);
    expect(runs).toContain(
      `marfa server run --dir ${install.installDir} --check`,
    );
    expect(runs).toContain(
      `marfa-server --can-open ${install.server.sqlitePath}`,
    );

    // Only the release's two files and its proof were asked for, the proof
    // before the archive.
    expect(paths.filter((path) => path !== "/latest")).toEqual([
      `${DOWNLOADS}/marfa-${RELEASE}-checksums.txt`,
      proofPath(made.checksums),
      `${DOWNLOADS}/${archiveName()}`,
    ]);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when the download does not match the release's checksum",
  async () => {
    const install = await failing();
    const mark = install.runs().length;
    await offer(install);
    plan.checksums = spoiled();
    const last = await endsFailed(install);
    expect(last.reason).toMatch(/does not match the release's checksum/);
    expectUnchanged(install, "a wrong checksum");
    expect(install.runs().slice(mark), "nothing downloaded was run").toEqual(
      [],
    );
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when a new program reports another release",
  async () => {
    const install = await failing();
    const reporting: [Partial<Behavior>, RegExp][] = [
      [
        { serverReports: "9.9.8" },
        /marfa-server reports 'marfa-server 9\.9\.8'/,
      ],
      [{ marfaReports: "9.9.8" }, /marfa reports 'marfa 9\.9\.8'/],
    ];
    for (const [other, reason] of reporting) {
      await offer(install, { ...GOOD, ...other });
      const last = await endsFailed(install);
      expect(last.reason, JSON.stringify(other)).toMatch(reason);
      expectUnchanged(install, JSON.stringify(other));
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when a new program will not run",
  async () => {
    const install = await failing();
    for (const name of PROGRAMS) {
      await offer(install, { ...GOOD, versionFails: name });
      const last = await endsFailed(install);
      expect(last.reason, name).toMatch(
        new RegExp(`The downloaded ${name} does not run on this machine`),
      );
      expectUnchanged(install, `${name} that will not run`);
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when the new server refuses the database",
  async () => {
    const install = await failing();
    const mark = install.runs().length;
    await offer(install, { ...GOOD, canOpen: "refuses" });
    const last = await endsFailed(install);
    expect(last.reason).toMatch(/will not run on this server's settings/);
    expect(last.reason).toMatch(/will not open the database/);
    expectUnchanged(install, "a refused database");
    expect(install.runs().slice(mark)).toContain(
      `marfa-server --can-open ${install.server.sqlitePath}`,
    );
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when the new marfa will not run the install",
  async () => {
    const install = await failing();
    const mark = install.runs().length;
    await offer(install, { ...GOOD, marfaChecks: false });
    const last = await endsFailed(install);
    expect(last.reason).toMatch(/will not run this install/);
    expectUnchanged(install, "a marfa that refuses the install");
    expect(install.runs().slice(mark)).toContain(
      `marfa server run --dir ${install.installDir} --check`,
    );
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when the download fails or the disk has too little room",
  async () => {
    const install = await failing();
    await offer(install, GOOD, { archiveStatus: 404 });
    const missing = await endsFailed(install);
    expect(missing.reason).toMatch(/could not be downloaded/);
    expectUnchanged(install, "a download that failed");

    paths = [];
    await offer(install, GOOD, { declared: 2 ** 50 });
    const room = await endsFailed(install);
    expect(room.reason).toMatch(/not enough room/);
    expectUnchanged(install, "too little room");
    expect(archiveRequests(), "nothing was fetched").toBe(0);

    // The witness: the same release, sized as it is, is fetched.
    await offer(install, GOOD, { archiveStatus: 404 });
    await endsFailed(install);
    expect(archiveRequests()).toBe(1);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

/** The update ends failed, with nothing of the release unpacked, run or left. */
async function refusedUnrun(
  install: Installed,
  reason: RegExp,
  what: string,
): Promise<void> {
  paths = [];
  const mark = install.runs().length;
  const last = await endsFailed(install);
  expect(last.reason, what).toMatch(reason);
  expectUnchanged(install, what);
  expect(install.runs().slice(mark), `${what}: nothing was run`).toEqual([]);
}

/**
 * The witness for a refused proof: the same release with its own proof is
 * downloaded, unpacked and asked about the database, which it refuses so that
 * the server stays up.
 */
async function provenReaches(install: Installed): Promise<void> {
  await offer(install, { ...GOOD, canOpen: "refuses" });
  paths = [];
  const last = await endsFailed(install);
  expect(last.reason).toMatch(/will not run on this server's settings/);
  expect(archiveRequests()).toBe(1);
}

it(
  "refuses an update whose release has no proof of origin, before it downloads the archive",
  async () => {
    const install = await failing();
    const answers: [string, { status: number; body: string }, RegExp][] = [
      ["no attestation", { status: 404, body: "" }, /has no proof/],
      [
        "an empty list",
        { status: 200, body: `{"attestations":[]}` },
        /has no proof/,
      ],
      [
        "a proof given only as a link",
        {
          status: 200,
          body: `{"attestations":[{"bundle":null,"bundle_url":"${origin()}/elsewhere"}]}`,
        },
        /does not carry the proof itself/,
      ],
    ];
    for (const [what, proof, reason] of answers) {
      await offer(install, GOOD, { proof });
      await refusedUnrun(install, reason, what);
      expect(archiveRequests(), what).toBe(0);
      expect(paths, what).not.toContain("/elsewhere");
    }
    await provenReaches(install);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "refuses an update whose proof is not of Marfa's release workflow on the release's tag",
  async () => {
    const install = await failing();
    const right = releaseClaims(RELEASE);
    const other = releaseClaims("9.9.8");
    const wrong: Record<string, Record<string, string>> = {
      "another repository's number": { ...right, repository_id: "1" },
      "another owner's number": { ...right, owner_id: "1" },
      "another workflow": {
        ...right,
        build_config: right.build_config!.replace("release.yml", "ci.yml"),
      },
      "another release's tag": other,
      "a branch": { ...right, source_ref: "refs/heads/main" },
      "another event": { ...right, trigger: "workflow_dispatch" },
      "a runner of the project's own": { ...right, runner: "self-hosted" },
      "another identity provider": {
        ...right,
        issuer: "https://accounts.example.com",
      },
    };
    for (const [what, claims] of Object.entries(wrong)) {
      await offer(install);
      plan.proof = { status: 200, body: proofOf(plan.made, undefined, claims) };
      await refusedUnrun(install, /proof .* does not hold/, what);
      expect(archiveRequests(), what).toBe(0);
    }
    await offer(install);
    plan.proof = {
      status: 200,
      body: proofOf(plan.made).replace(
        "https://slsa.dev/provenance/v1",
        "https://slsa.dev/provenance/v0.2",
      ),
    };
    await refusedUnrun(install, /not a record of how a build/, "a predicate");

    // The witness: one proof that passes is enough beside one that does not.
    await offer(install, { ...GOOD, canOpen: "refuses" });
    const passing = JSON.parse(proofOf(plan.made)) as {
      attestations: unknown[];
    };
    const branch = JSON.parse(
      proofOf(plan.made, undefined, wrong["a branch"]),
    ) as { attestations: unknown[] };
    plan.proof = {
      status: 200,
      body: JSON.stringify({
        attestations: [...branch.attestations, ...passing.attestations],
      }),
    };
    paths = [];
    const reached = await endsFailed(install);
    expect(reached.reason).toMatch(/will not run on this server's settings/);
    expect(archiveRequests()).toBe(1);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "refuses a replaced archive though the replacement checksum file matches it",
  async () => {
    const install = await failing();
    const published = makeRelease(GOOD, install.log);
    const replaced: Behavior = { ...GOOD, canOpen: "refuses" };

    // GitHub holds a proof of the published files and none of the replacements.
    await offer(install, replaced);
    expect(plan.made.checksums).not.toBe(published.checksums);
    plan.proof = { status: 404, body: "" };
    await refusedUnrun(install, /has no proof/, "no proof of the replacement");
    expect(archiveRequests()).toBe(0);

    // The published release's proof does not name the replacement checksum file.
    plan.proof = { status: 200, body: proofOf(published) };
    await refusedUnrun(
      install,
      new RegExp(`does not name this marfa-${RELEASE}-checksums`),
      "the published release's proof",
    );
    expect(archiveRequests()).toBe(0);

    // A proof of the checksum file that names the published archive.
    plan.proof = { status: 200, body: proofOf(published, plan.checksums) };
    await refusedUnrun(
      install,
      new RegExp(`does not name this ${archiveName()}`),
      "a proof that names another archive",
    );
    expect(archiveRequests()).toBe(1);
    await provenReaches(install);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs as they were when the proof of origin cannot be fetched",
  async () => {
    const install = await failing();
    const answers: [number, string, RegExp][] = [
      [403, "", /asked it too often/],
      [429, "", /asked it too often/],
      [500, "", /could not be fetched.*answered 500/],
      [200, " ".repeat((4 << 20) + 1), /larger than a proof is/],
      [200, "<html>", /was not a list of proofs/],
    ];
    for (const [status, body, reason] of answers) {
      await offer(install, GOOD, { proof: { status, body } });
      await refusedUnrun(install, reason, `${status}`);
      expect(archiveRequests()).toBe(0);
    }

    // A redirect to another address is not followed.
    const { port } = feed.address() as AddressInfo;
    await offer(install, GOOD, {
      proof: {
        status: 302,
        body: "",
        location: `http://localhost:${port}/moved/proof`,
      },
    });
    await refusedUnrun(install, /redirected/, "a redirected proof");
    expect(paths).not.toContain("/moved/proof");
    await offer(install, GOOD, {
      proof: { status: 302, body: "", location: `${origin()}/moved/proof` },
    });
    await refusedUnrun(install, /has no proof/, "a redirect on the address");
    expect(paths, "the witness: this one is followed").toContain(
      "/moved/proof",
    );
    await provenReaches(install);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "verifies the proof GitHub holds for a published release with Sigstore, and refuses a checksum file it does not cover",
  async () => {
    // A server of its own, with no stand-in for Sigstore.
    const install = await installed("updates-swap-sigstore", "sigstore");
    const recorded = (name: string): string =>
      readFileSync(
        join(
          import.meta.dirname,
          "../../../../core/marfa-server/src/app/updates/origin",
          name,
        ),
        "utf8",
      );
    const published = "0.0.121";
    const sums = recorded(`release-${published}-checksums.txt`);
    const proof = {
      status: 200,
      body: recorded(`release-${published}-attestations.json`),
    };
    const downloads = `/withmarfa/marfa/releases/download/v${published}`;
    const sumsPath = `${downloads}/marfa-${published}-checksums.txt`;
    const archivePath = `${downloads}/marfa-${published}-${platformName()}.tar.gz`;
    const serve = async (checksums: string) => {
      await offer(install, GOOD, {
        announce: published,
        checksums,
        proof,
        files: { [sumsPath]: checksums, [archivePath]: "not the archive" },
      });
      paths = [];
      const previous = await finishedAt(install);
      const begun = await install.operator.startUpdate();
      expect(begun.status, JSON.stringify(begun.error)).toBe(202);
      const last = await endedAfter(install, previous);
      expect(last.outcome).toBe("failed");
      return last.reason;
    };

    // The proof holds, so the archive is downloaded, and it is not the one the
    // release published.
    expect(await serve(sums)).toMatch(/does not match the release's checksum/);
    expect(paths).toContain(proofPath(sums));
    expect(paths).toContain(archivePath);

    const altered = sums.replace(/^[0-9a-f]/, (first) =>
      first === "0" ? "1" : "0",
    );
    expect(altered).not.toBe(sums);
    expect(await serve(altered)).toMatch(/proof .* does not hold/);
    expect(paths).toContain(proofPath(altered));
    expect(paths).not.toContain(archivePath);
    expectUnchanged(install, "a proof that does not hold");
    expect(install.runs()).toEqual([]);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "follows a redirect of a release's file only on the address it asks, and asks no other host",
  async () => {
    const install = await failing();
    const { port } = feed.address() as AddressInfo;
    paths = [];
    await offer(install);
    plan.archiveRedirect = `http://localhost:${port}/moved/archive`;
    const refused = await endsFailed(install);
    expect(refused.reason).toMatch(/redirected/);
    expect(paths).not.toContain("/moved/archive");
    expectUnchanged(install, "a redirect to another host");

    // The witness: the same redirect on the address asked is followed, and the
    // archive it leads to is read, as the checksum it fails shows.
    paths = [];
    await offer(install);
    plan.checksums = spoiled();
    plan.archiveRedirect = `${origin()}/moved/archive`;
    const followed = await endsFailed(install);
    expect(paths).toContain("/moved/archive");
    expect(followed.reason).toMatch(/does not match the release's checksum/);
    expectUnchanged(install, "a redirect on the address asked");
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "removes the folders an earlier update left beside the programs when an update starts, and leaves a link or a file under such a name",
  async () => {
    const install = await failing();
    const left = join(install.programs, ".marfa-update-0.0.1");
    const link = join(install.programs, ".marfa-update-link");
    const file = join(install.programs, ".marfa-update-file");
    const elsewhere = tempFolder("marfa-linked-");
    try {
      rmSync(left, { recursive: true, force: true });
      rmSync(link, { force: true });
      rmSync(file, { force: true });
      mkdirSync(left);
      writeFileSync(join(left, "marfa-server"), "half unpacked");
      writeFileSync(join(elsewhere, "kept"), "kept");
      symlinkSync(elsewhere, link);
      writeFileSync(file, "kept");
      expect(existsSync(left)).toBe(true);

      await offer(install);
      plan.checksums = spoiled();
      await endsFailed(install);

      expect(existsSync(left)).toBe(false);
      expect(
        readdirSync(install.programs)
          .filter((name) => name !== LOCK)
          .sort(),
      ).toEqual([
        ".marfa-update-file",
        ".marfa-update-link",
        "marfa",
        "marfa-server",
      ]);
      expect(readFileSync(join(elsewhere, "kept"), "utf8")).toBe("kept");
      expect(readFileSync(file, "utf8")).toBe("kept");
    } finally {
      // The cases that share this server expect only its programs beside it.
      rmSync(link, { force: true });
      rmSync(file, { force: true });
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "reports the outcome of the later update to a release, not the earlier one's",
  async () => {
    const install = await failing();
    await offer(install);
    plan.checksums = spoiled();
    const first = await endsFailed(install);
    expect(first.reason).toMatch(/does not match the release's checksum/);

    await offer(install, { ...GOOD, canOpen: "refuses" });
    const second = await endsFailed(install);
    expect(second.release).toBe(first.release);
    expect(second.reason).toMatch(/will not run on this server's settings/);
    expect(second.reason).not.toBe(first.reason);
    expect(Date.parse(second.finished_at)).toBeGreaterThanOrEqual(
      Date.parse(first.finished_at),
    );
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "answers a second start while an update runs with the update that runs, and starts no second one",
  async () => {
    const install = await failing();
    paths = [];
    await offer(install);
    plan.checksums = spoiled();
    const held = holdArchive();
    const before = await started(install.operator);
    const previous = await finishedAt(install);
    try {
      const first = await install.operator.startUpdate();
      expect(first.status, JSON.stringify(first.error)).toBe(202);
      await held.asked;
      for (let again = 0; again < 2; again += 1) {
        const second = await install.operator.startUpdate();
        expect(second.status, JSON.stringify(second.error)).toBe(202);
        expect(second.data.progress).toEqual({
          state: "fetching",
          release: RELEASE,
        });
      }
      expect(await started(install.operator)).toBe(before + 1);
    } finally {
      held.release();
    }
    await endedAfter(install, previous);
    expect(archiveRequests(), "one download for three starts").toBe(1);
    expect(await started(install.operator)).toBe(before + 1);

    // The witness: once it has ended, a start begins an update of its own.
    plan.hold = undefined;
    await endsFailed(install);
    expect(archiveRequests()).toBe(2);
    expect(await started(install.operator)).toBe(before + 2);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the programs alone while an earlier update of them has not settled, and says why",
  async () => {
    const install = await installed("updates-swap-unsettled");
    paths = [];
    await offer(install);
    const next = join(install.programs, ".marfa.next");
    writeFileSync(next, "the earlier update's marfa");
    const refused = await endsFailed(install);
    expect(refused.reason).toMatch(/has not settled/);
    expect(readFileSync(next, "utf8")).toBe("the earlier update's marfa");
    expect(paths.filter((path) => path !== "/latest")).toEqual([]);
    for (const name of PROGRAMS) {
      expect(digest(join(install.programs, name))).toBe(install.before[name]);
    }
    expect(existsSync(join(install.programs, ".marfa-server.previous"))).toBe(
      false,
    );

    // The witness: with the earlier update gone, the same update swaps.
    rmSync(next);
    const begun = await install.operator.startUpdate();
    expect(begun.status, JSON.stringify(begun.error)).toBe(202);
    expect((await install.server.exit()).code).toBe(75);
    expect(digest(join(install.programs, "marfa-server"))).not.toBe(
      install.before["marfa-server"],
    );
    expect(
      readFileSync(join(install.programs, "marfa-server")).equals(
        plan.made.programs["marfa-server"],
      ),
    ).toBe(true);
  },
  FRESH_SERVER_TIMEOUT_MS,
);

async function maintainer(install: Installed): Promise<McpConnection> {
  const minted = await controlRequest(install.server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label: "updates swap",
      source: `updates-swap-${randomUUID()}`,
      permissions: ["instance.maintain"],
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return connectMcp(
    install.server.apiUrl,
    minted.body.key as string,
    "2026-07-28",
    "/mcp/admin",
  );
}

it(
  "downloads a release's files only at a public address, though allow_private_addresses is true, and asks nothing where the name resolves to a loopback one",
  async () => {
    // A server of its own, since the resolver fault stays with the server.
    const install = await installed("updates-swap-public");
    const written = await controlRequest(
      install.server.controlSocket,
      "/config",
      {
        method: "PATCH",
        body: { allow_private_addresses: true },
      },
    );
    expect(written.status, JSON.stringify(written.body)).toBe(200);
    expect(written.body).toMatchObject({ allow_private_addresses: true });
    let connections = 0;
    const counted = () => {
      connections += 1;
    };
    host = "api.github.com";
    feed.on("connection", counted);
    try {
      // Set first, so no real lookup is made; `a>b` is judged at a and reached at b.
      await install.server.setFault(
        "resolve:api.github.com=93.184.216.34>127.0.0.1",
      );
      await install.server.setFault(`release-feed=${origin()}/latest`);
      await offer(install, GOOD, { archiveStatus: 500 });

      // The witness: judged public, the archive is asked for.
      paths = [];
      const answered = await endsFailed(install);
      expect(answered.reason).toContain("500");
      expect(archiveRequests()).toBe(1);

      await install.server.setFault("resolve:api.github.com=127.0.0.1");
      paths = [];
      connections = 0;
      const refused = await endsFailed(install);
      expect(refused.reason).toContain("not public");
      expect(connections).toBe(0);
      expect(paths).toEqual([]);
      expectUnchanged(install, "a download from an address that is not public");
    } finally {
      host = "127.0.0.1";
      feed.off("connection", counted);
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "previews the release an update would move to with a confirmation, starts nothing, and starts the update on the confirmation",
  async () => {
    const install = await failing();
    paths = [];
    await offer(install);
    plan.checksums = spoiled();
    const connection = await maintainer(install);
    try {
      const running = (await install.operator.getUpdate()).data.release;
      const before = await started(install.operator);
      const previous = await finishedAt(install);

      const preview = toolResult(
        await callTool(connection, "marfa_update_server", {}),
      );
      expect(preview.release).toBe(running);
      expect(preview.to).toBe(RELEASE);
      expect(typeof preview.confirm).toBe("string");
      expect(preview).not.toHaveProperty("started");
      expect((await install.operator.getUpdate()).data.progress).toEqual({
        state: "idle",
        release: null,
      });
      expect(await started(install.operator)).toBe(before);
      expect(archiveRequests(), "nothing was fetched").toBe(0);

      // The witness: the confirmation the preview gave starts the update.
      const confirmed = toolResult(
        await callTool(connection, "marfa_update_server", {
          confirm: preview.confirm as string,
        }),
      );
      expect(confirmed.started).toBe(true);
      await endedAfter(install, previous);
      expect(await started(install.operator)).toBe(before + 1);
      expect(archiveRequests()).toBe(1);
    } finally {
      await connection.close();
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "refuses a confirmation whose preview named a release that a newer one has since replaced, answers a new preview, and starts nothing",
  async () => {
    const install = await failing();
    paths = [];
    await offer(install);
    const connection = await maintainer(install);
    try {
      const before = await started(install.operator);
      const previous = await finishedAt(install);
      const first = toolResult(
        await callTool(connection, "marfa_update_server", {}),
      );
      expect(first.to).toBe(RELEASE);

      await offer(install, GOOD, { announce: "9.9.10" });
      const refused = toolError(
        await callTool(connection, "marfa_update_server", {
          confirm: first.confirm as string,
        }),
      );
      expect(refused.code).toBe("confirmation_stale");
      expect(refused.to).toBe("9.9.10");
      expect(refused.confirm).not.toBe(first.confirm);
      expect((await install.operator.getUpdate()).data.progress).toEqual({
        state: "idle",
        release: null,
      });
      expect(await started(install.operator)).toBe(before);
      expect(paths.filter((path) => path.includes("/download/"))).toEqual([]);

      // The witness: the new preview's confirmation starts the update to the newer release.
      const confirmed = toolResult(
        await callTool(connection, "marfa_update_server", {
          confirm: refused.confirm as string,
        }),
      );
      expect(confirmed.started).toBe(true);
      const last = await endedAfter(install, previous);
      expect(last.release).toBe("9.9.10");
      // The stand-in answers 404 for 9.9.10's files, so this update fails and the shared server stays up.
      expect(last.outcome).toBe("failed");
      expect(await started(install.operator)).toBe(before + 1);
    } finally {
      await connection.close();
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);
