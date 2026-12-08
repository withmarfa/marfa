import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { BOOT_BUDGET_MS, sweepStaleFolders } from "./stale-folders.js";

const made: string[] = [];
const children: number[] = [];

function dir(): string {
  const folder = realpathSync(mkdtempSync(join(tmpdir(), "marfa-sweep-test-")));
  made.push(folder);
  return folder;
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
  for (const folder of made.splice(0)) {
    rmSync(folder, { recursive: true, force: true });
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
    expect(sweepStaleFolders(root)).toEqual([gone]);
    expect(existsSync(gone)).toBe(false);
    expect(existsSync(live)).toBe(true);
  });

  it("removes a run folder whose maker is gone, and keeps one whose maker is running", () => {
    const root = dir();
    const gone = join(root, `marfa-r-${String(deadPid())}-abc123`);
    const live = join(root, `marfa-r-${String(process.pid)}-abc123`);
    mkdirSync(gone);
    mkdirSync(live);
    sweepStaleFolders(root);
    expect(existsSync(gone)).toBe(false);
    expect(existsSync(live)).toBe(true);
  });

  it("goes by the process a control folder records, a supervisor that another process started", () => {
    const root = dir();
    const sleeper = spawn("sleep", ["300"], { stdio: "ignore" });
    children.push(sleeper.pid!);
    const live = join(root, "c-abc123");
    const gone = join(root, "c-def456");
    mkdirSync(live);
    mkdirSync(gone);
    writeFileSync(join(live, "owner"), String(sleeper.pid));
    writeFileSync(join(gone, "owner"), String(deadPid()));
    sweepStaleFolders(root);
    expect(existsSync(live)).toBe(true);
    expect(existsSync(gone)).toBe(false);
  });

  it("keeps a control folder with no record while a boot may still be writing it, and removes it after", () => {
    const root = dir();
    const folder = join(root, "c-abc123");
    mkdirSync(folder);
    expect(sweepStaleFolders(root)).toEqual([]);
    expect(existsSync(folder)).toBe(true);
    const later = Date.now() + BOOT_BUDGET_MS + 1_000;
    expect(sweepStaleFolders(root, later)).toEqual([folder]);
    expect(existsSync(folder)).toBe(false);
  });

  it("removes a folder holding files with no access", () => {
    const root = dir();
    const folder = join(root, `t-${String(deadPid())}-locked-abc123`);
    mkdirSync(join(folder, "shut"), { recursive: true });
    writeFileSync(join(folder, "shut", "inside"), "x");
    spawnSync("chmod", ["000", join(folder, "shut")]);
    sweepStaleFolders(root);
    expect(existsSync(folder)).toBe(false);
  });

  it("follows no symbolic link, and leaves the target alone", () => {
    const root = dir();
    const target = dir();
    writeFileSync(join(target, "precious"), "x");
    const link = join(root, `t-${String(deadPid())}-link-abc123`);
    symlinkSync(target, link);
    expect(sweepStaleFolders(root)).toEqual([]);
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
    expect(sweepStaleFolders(root, Date.now() + 10 * BOOT_BUDGET_MS)).toEqual(
      [],
    );
  });

  it("does not fail on a folder that is not there", () => {
    expect(sweepStaleFolders(join(dir(), "missing"))).toEqual([]);
  });
});
