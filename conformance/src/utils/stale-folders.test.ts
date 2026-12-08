import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  BOOT_BUDGET_MS,
  sweepRunFolders,
  sweepStaleFolders,
} from "./stale-folders.js";
import { tempFolder } from "./temp-folder.js";

const children: number[] = [];

async function until(done: () => boolean): Promise<void> {
  for (let i = 0; i < 200 && !done(); i++)
    await new Promise((r) => setTimeout(r, 25));
}

function dir(): string {
  return tempFolder("marfa-sweep-test-");
}

function deadPid(): number {
  const ended = spawnSync(process.execPath, ["-e", ""]);
  return ended.pid;
}

afterEach(() => {
  for (const pid of children.splice(0)) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {}
  }
});

describe("sweeping the folders earlier runs left", () => {
  it("removes a short folder whose maker is gone, and keeps one whose maker is running", () => {
    const root = dir();
    const gone = join(root, `t-${String(deadPid())}-marfa-x-abc123`);
    const live = join(root, `t-${String(process.pid)}-marfa-x-abc123`);
    for (const folder of [gone, live]) {
      mkdirSync(folder);
      writeFileSync(join(folder, "file"), "x");
    }
    expect(sweepStaleFolders(root, "socket root")).toEqual([gone]);
    expect(existsSync(gone)).toBe(false);
    expect(existsSync(live)).toBe(true);
  });

  it("removes a run folder whose maker is gone, and keeps one whose maker is running", () => {
    const root = dir();
    const gone = join(root, `marfa-r-${String(deadPid())}-abc123`);
    const live = join(root, `marfa-r-${String(process.pid)}-abc123`);
    mkdirSync(gone);
    mkdirSync(live);
    sweepStaleFolders(root, "run folders");
    expect(existsSync(gone)).toBe(false);
    expect(existsSync(live)).toBe(true);
  });

  it("goes by the process a control folder records, a supervisor that another process started", () => {
    const root = dir();
    const sleeper = spawn("sleep", ["300"], {
      stdio: "ignore",
      detached: true,
    });
    children.push(sleeper.pid!);
    const live = join(root, "c-abc123");
    const gone = join(root, "c-def456");
    mkdirSync(live);
    mkdirSync(gone);
    writeFileSync(join(live, "owner"), String(sleeper.pid));
    writeFileSync(join(gone, "owner"), String(deadPid()));
    sweepStaleFolders(root, "socket root");
    expect(existsSync(live)).toBe(true);
    expect(existsSync(gone)).toBe(false);
  });

  it("keeps a control folder while any member of its supervisor's group runs", async () => {
    const root = dir();
    const supervisor = spawn("sh", ["-c", "sleep 300 & echo $!; exit 0"], {
      stdio: ["ignore", "pipe", "ignore"],
      detached: true,
    });
    const member = await new Promise<number>((done) => {
      supervisor.stdout.once("data", (chunk: Buffer) => {
        done(Number(chunk.toString().trim()));
      });
    });
    children.push(member);
    await new Promise((r) => supervisor.once("exit", r));
    const folder = join(root, "c-abc123");
    mkdirSync(folder);
    writeFileSync(join(folder, "owner"), String(supervisor.pid));
    expect(sweepStaleFolders(root, "socket root")).toEqual([]);
    expect(existsSync(folder)).toBe(true);
    process.kill(member, "SIGKILL");
    await until(() => sweepStaleFolders(root, "socket root").length > 0);
    expect(existsSync(folder)).toBe(false);
  });

  it("keeps a control folder with no record while a boot may still be writing it, and removes it after", () => {
    const root = dir();
    const folder = join(root, "c-abc123");
    mkdirSync(folder);
    expect(sweepStaleFolders(root, "socket root")).toEqual([]);
    expect(existsSync(folder)).toBe(true);
    const later = Date.now() + BOOT_BUDGET_MS + 1_000;
    expect(sweepStaleFolders(root, "socket root", later)).toEqual([folder]);
    expect(existsSync(folder)).toBe(false);
  });

  it("removes a folder holding files with no access", () => {
    const root = dir();
    const folder = join(root, `t-${String(deadPid())}-locked-abc123`);
    mkdirSync(join(folder, "shut"), { recursive: true });
    writeFileSync(join(folder, "shut", "inside"), "x");
    spawnSync("chmod", ["000", join(folder, "shut")]);
    sweepStaleFolders(root, "socket root");
    expect(existsSync(folder)).toBe(false);
  });

  it("follows no symbolic link, and leaves the target alone", () => {
    const root = dir();
    const target = dir();
    writeFileSync(join(target, "precious"), "x");
    const link = join(root, `t-${String(deadPid())}-link-abc123`);
    symlinkSync(target, link);
    expect(sweepStaleFolders(root, "socket root")).toEqual([]);
    expect(existsSync(link)).toBe(true);
    expect(existsSync(join(target, "precious"))).toBe(true);
  });

  it("leaves a name that is not one of its own", () => {
    const root = dir();
    for (const name of [
      "marfa-r-abc123",
      "marfa-control-abc123",
      "c-abc",
      `other-${String(deadPid())}`,
    ]) {
      mkdirSync(join(root, name));
      utimesSync(join(root, name), 1, 1);
    }
    for (const where of ["run folders", "socket root"] as const) {
      expect(
        sweepStaleFolders(root, where, Date.now() + 10 * BOOT_BUDGET_MS),
      ).toEqual([]);
    }
  });

  it("does not fail on a folder that is not there", () => {
    expect(sweepStaleFolders(join(dir(), "missing"), "socket root")).toEqual(
      [],
    );
  });

  it("sweeps the temporary folder for run folders only, leaving what is not Marfa's", () => {
    const root = dir();
    const previous = process.env.TMPDIR;
    const foreign = ["c-abc123", `t-${String(deadPid())}-x`];
    for (const name of foreign) {
      mkdirSync(join(root, name));
      utimesSync(join(root, name), 1, 1);
    }
    const dead = join(root, `marfa-r-${String(deadPid())}-abc123`);
    mkdirSync(dead);
    process.env.TMPDIR = root;
    try {
      expect(sweepRunFolders()).toEqual([dead]);
    } finally {
      if (previous === undefined) delete process.env.TMPDIR;
      else process.env.TMPDIR = previous;
    }
    for (const name of foreign) expect(existsSync(join(root, name))).toBe(true);
  });
});
