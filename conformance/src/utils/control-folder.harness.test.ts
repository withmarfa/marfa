import { spawn } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { bootUnclaimedServer } from "../../scripts/marfa-server.js";
import { processAlive, signalGroup } from "./server-process.js";
import { sweepRunFolders } from "./stale-folders.js";
import { socketRoot } from "./socket-root.js";
import { tempFolder } from "./temp-folder.js";

const here = dirname(fileURLToPath(import.meta.url));
const conformance = resolve(here, "../..");
const script = resolve(conformance, "scripts/marfa-server.ts");

const groups: number[] = [];
afterEach(() => {
  for (const group of groups.splice(0)) signalGroup(group, "SIGKILL");
});

function pidOf(state: string): number {
  const pid = Number(readFileSync(join(state, "server.pid"), "utf8"));
  groups.push(pid);
  return pid;
}

function run(
  args: string[],
  tmp: string,
): Promise<{ status: number | null; stderr: string }> {
  return new Promise((done) => {
    const child = spawn(
      process.execPath,
      ["--import", "tsx", script, ...args],
      {
        cwd: conformance,
        env: { ...process.env, TMPDIR: `${tmp}/` },
        stdio: ["ignore", "ignore", "pipe"],
      },
    );
    let stderr = "";
    child.stderr.setEncoding("utf8").on("data", (chunk: string) => {
      stderr += chunk;
    });
    child.once("close", (status) => {
      done({ status, stderr });
    });
  });
}

async function until(done: () => boolean, ms: number): Promise<boolean> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (done()) return true;
    await new Promise((r) => setTimeout(r, 200));
  }
  return done();
}

describe("the fixture server's control folder", () => {
  it("is in the socket root, with the supervisor recorded, and removed by a down run under another TMPDIR", async () => {
    const state = tempFolder("marfa-control-folder-");
    const elsewhere = tempFolder("marfa-other-tmp-");
    const { controlSocket } = await bootUnclaimedServer({ state, port: 0 });
    const supervisor = pidOf(state);
    const control = readFileSync(join(state, "control-directory"), "utf8");
    expect(dirname(control)).toBe(socketRoot());
    expect(dirname(controlSocket)).toBe(control);
    expect(readFileSync(join(control, "owner"), "utf8")).toBe(
      String(supervisor),
    );
    const down = await run(["down", "--state", state], elsewhere);
    expect(down.status, down.stderr).toBe(0);
    expect(existsSync(control)).toBe(false);
    expect(existsSync(join(state, "control-directory"))).toBe(false);
    expect(processAlive(supervisor)).toBe(false);
  }, 240_000);

  it("is removed, with its server, after the run that made them was killed outright and the next run swept", async () => {
    const root = tempFolder("marfa-killed-run-");
    const probe = join(root, "probe.mts");
    writeFileSync(
      probe,
      `import { mkdtempSync } from "node:fs";
import { join } from "node:path";
import { bootUnclaimedServer } from ${JSON.stringify(resolve(conformance, "scripts/marfa-server.ts"))};
const run = mkdtempSync(join(process.env.TMPDIR, "marfa-r-" + process.pid + "-"));
await bootUnclaimedServer({ state: join(run, "state"), port: 0 });
console.log(run);
setInterval(() => undefined, 1000);
`,
    );
    const child = spawn(process.execPath, ["--import", "tsx", probe], {
      cwd: conformance,
      env: {
        ...process.env,
        TMPDIR: `${root}/`,
        CONFORMANCE_SERVER_WATCH_MS: "500",
      },
      stdio: ["ignore", "pipe", "inherit"],
    });
    let run = "";
    await new Promise<void>((done, fail) => {
      child.stdout.setEncoding("utf8").on("data", (chunk: string) => {
        run += chunk;
        if (/marfa-r-\d+-\w+\n$/.test(run)) done();
      });
      child.once("exit", () => {
        fail(new Error("the probe ended before it booted a server"));
      });
    });
    run = run.trim().split("\n").pop()!;
    const state = join(run, "state");
    const supervisor = pidOf(state);
    const control = readFileSync(join(state, "control-directory"), "utf8");
    // The witness: both are there while the run is alive, and after its kill.
    child.kill("SIGKILL");
    await new Promise((r) => child.once("exit", r));
    expect(existsSync(control)).toBe(true);
    expect(processAlive(supervisor)).toBe(true);
    expect(existsSync(run)).toBe(true);

    const previous = process.env.TMPDIR;
    process.env.TMPDIR = `${root}/`;
    try {
      expect(sweepRunFolders()).toEqual([run]);
    } finally {
      if (previous === undefined) delete process.env.TMPDIR;
      else process.env.TMPDIR = previous;
    }
    expect(existsSync(run)).toBe(false);
    expect(await until(() => !processAlive(supervisor), 30_000)).toBe(true);
    expect(existsSync(control)).toBe(false);
  }, 240_000);
});
