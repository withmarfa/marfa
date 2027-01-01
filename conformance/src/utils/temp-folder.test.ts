import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ON_MACOS } from "./platform.js";
import {
  detachImageAtCleanup,
  isRunning,
  onCleanup,
  removeTempFolder,
  removeTempFolders,
  RUN_LIST_VARIABLE,
  stopChildAtCleanup,
  tempFolder,
  unlockAndRemove,
} from "./temp-folder.js";
import listRunFolders from "./temp-folder-run.js";
import { sweepStaleImages } from "./stale-folders.js";
import { socketRoot } from "./socket-root.js";

const here = dirname(fileURLToPath(import.meta.url));
const helper = resolve(here, "temp-folder.ts");

function bare(): string {
  return realpathSync(mkdtempSync(join(tmpdir(), "marfa-temp-folder-test-")));
}

function locked(root: string): void {
  const shut = join(root, "shut");
  mkdirSync(shut);
  writeFileSync(join(shut, "inside"), "x");
  chmodSync(shut, 0o000);
  if (process.platform !== "darwin") return;
  const held = join(root, "held");
  writeFileSync(held, "x");
  execFileSync("chflags", ["uchg", held]);
  const guarded = join(root, "guarded");
  mkdirSync(guarded);
  execFileSync("chmod", ["+a", "everyone deny delete", guarded]);
}

describe("removing what a run made", () => {
  it("cannot be done by a plain removal when a fixture locked what it made", () => {
    // The witness: the same tree resists `rmSync`, so the next test proves the unlocking and not an easy case.
    const root = bare();
    try {
      locked(root);
      if (process.getuid?.() !== 0) {
        expect(() => rmSync(root, { recursive: true })).toThrow();
      }
    } finally {
      unlockAndRemove(root);
    }
    expect(existsSync(root)).toBe(false);
  });

  it("removes a folder holding a file with no access, an immutable file and a deny-delete rule", () => {
    const root = bare();
    locked(root);
    unlockAndRemove(root);
    expect(existsSync(root)).toBe(false);
  });

  it("removes the folders a process made, after undoing what it registered, last first", () => {
    const first = tempFolder("marfa-temp-folder-test-");
    const second = tempFolder("marfa-temp-folder-test-");
    locked(second);
    const seen: string[] = [];
    onCleanup(() => {
      seen.push(`first ${String(existsSync(first))}`);
    });
    onCleanup(() => {
      seen.push(`second ${String(existsSync(second))}`);
      throw new Error("an action that fails");
    });
    expect(() => {
      removeTempFolders();
    }).toThrow("an action that fails");
    expect(seen).toEqual(["second true", "first true"]);
    expect(existsSync(first)).toBe(false);
    expect(existsSync(second)).toBe(false);
  });

  it("refuses a path it did not make", () => {
    const outside = bare();
    try {
      expect(() => {
        removeTempFolder(outside);
      }).toThrow("was not made by tempFolder");
      expect(existsSync(outside)).toBe(true);
    } finally {
      rmSync(outside, { recursive: true, force: true });
    }
  });

  it("stops a child process the fixture started and has not seen end", () => {
    const child = spawn("sleep", ["300"], { stdio: "ignore" });
    stopChildAtCleanup(child);
    expect(child.pid !== undefined && isRunning(child.pid)).toBe(true);
    removeTempFolders();
    expect(child.pid !== undefined && isRunning(child.pid)).toBe(false);
  });

  function attachImage(folder: string) {
    const mount = join(folder, "volume");
    mkdirSync(mount, { recursive: true });
    const image = join(folder, "case.sparseimage");
    execFileSync("hdiutil", [
      "create",
      "-size",
      "16m",
      "-type",
      "SPARSE",
      "-fs",
      "APFS",
      "-volname",
      "conformance",
      image,
    ]);
    execFileSync("hdiutil", [
      "attach",
      image,
      "-mountpoint",
      mount,
      "-nobrowse",
      "-noautoopen",
    ]);
    const attached = () =>
      spawnSync("hdiutil", ["info"], { encoding: "utf8" }).stdout.includes(
        image,
      );
    return { image, mount, attached };
  }

  it.each(["mounted", "no longer mounted"])(
    "detaches a disk image its fixture attached, with its volume %s",
    ON_MACOS,
    (state) => {
      const root = tempFolder("marfa-temp-folder-image-");
      const { mount, attached } = attachImage(root);
      detachImageAtCleanup(mount);
      if (state === "no longer mounted") {
        execFileSync("diskutil", ["unmount", mount]);
      }
      expect(
        attached(),
        "the witness: an unmounted volume leaves its image attached",
      ).toBe(true);
      removeTempFolders();
      expect(attached()).toBe(false);
      expect(existsSync(root)).toBe(false);
    },
  );

  it(
    "detaches the disk image an ended run left, its file gone too, and keeps a live run's",
    ON_MACOS,
    async () => {
      const root = tempFolder("marfa-temp-folder-stale-");
      const ending = spawn("sleep", ["300"], { stdio: "ignore" });
      stopChildAtCleanup(ending);
      const left = attachImage(
        join(root, `marfa-r-${String(ending.pid)}-abc123`),
      );
      detachImageAtCleanup(left.mount);
      const live = attachImage(
        join(root, `marfa-r-${String(process.pid)}-abc123`),
      );
      detachImageAtCleanup(live.mount);
      // As a run's temporary folder removed from outside leaves it: the file is gone and the disk is not.
      rmSync(left.image);
      expect(left.attached()).toBe(true);
      // Only now, since the setup of any other run on this machine sweeps an ended run's image too.
      ending.kill("SIGKILL");
      await once(ending, "exit");
      sweepStaleImages();
      expect(left.attached()).toBe(false);
      expect(live.attached()).toBe(true);
    },
  );
});

function run(body: string, signal?: NodeJS.Signals): Promise<string> {
  return new Promise((done, fail) => {
    const child = spawn(
      process.execPath,
      [
        "--import",
        "tsx",
        "--input-type=module",
        "-e",
        `import { tempFolder } from ${JSON.stringify(helper)};
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
const folder = tempFolder("marfa-temp-folder-child-");
process.stdout.write(folder + "\\n");
${body}`,
      ],
      { cwd: resolve(here, "../.."), stdio: ["ignore", "pipe", "inherit"] },
    );
    let output = "";
    child.stdout.setEncoding("utf8").on("data", (chunk: string) => {
      output += chunk;
      if (signal !== undefined && output.includes("ready")) child.kill(signal);
    });
    child.once("error", fail);
    child.once("close", () => {
      done(output.split("\n")[0]!);
    });
  });
}

describe("a process that ends before its tests do", () => {
  it("removes its folders when it exits", async () => {
    const folder = await run("");
    expect(folder).toMatch(/marfa-r-\d+-[A-Za-z0-9]{6}\//);
    expect(existsSync(folder)).toBe(false);
  });

  it.each(["SIGINT", "SIGTERM"] as const)(
    "removes its folders, locked ones too, when it gets %s part-way",
    async (signal) => {
      const folder = await run(
        `mkdirSync(folder + "/shut");
writeFileSync(folder + "/shut/inside", "x");
chmodSync(folder + "/shut", 0);
process.stdout.write("ready\\n");
setInterval(() => undefined, 1000);`,
        signal,
      );
      expect(existsSync(folder)).toBe(false);
    },
    30_000,
  );
});

describe("a run's own process that is interrupted", () => {
  async function keptAtSignal(joined: boolean): Promise<boolean> {
    const marker = join(bare(), "seen");
    const folder = await run(
      `import { joinRunList } from ${JSON.stringify(helper)};
import { existsSync } from "node:fs";
${joined ? 'joinRunList(() => folder + "/list");' : ""}
process.on("SIGINT", () => {
  writeFileSync(${JSON.stringify(marker)}, String(existsSync(folder)));
  process.exit(130);
});
process.stdout.write("ready\\n");
setInterval(() => undefined, 1000);`,
      "SIGINT",
    );
    const seen = readFileSync(marker, "utf8");
    rmSync(dirname(marker), { recursive: true, force: true });
    expect(existsSync(folder)).toBe(false);
    return seen === "true";
  }

  it("leaves its folders to the last teardown while the run is set up", async () => {
    expect(await keptAtSignal(false)).toBe(false);
    expect(await keptAtSignal(true)).toBe(true);
  }, 30_000);
});

describe("the run's check that nothing is left", () => {
  function runOnce(leave: boolean): () => void {
    const own = process.env[RUN_LIST_VARIABLE];
    const teardown = listRunFolders();
    const list = process.env[RUN_LIST_VARIABLE]!;
    let left: string | undefined;
    if (leave) {
      left = bare();
      writeFileSync(list, `${left}\n`);
    }
    return () => {
      try {
        teardown();
      } finally {
        if (own === undefined) delete process.env[RUN_LIST_VARIABLE];
        else process.env[RUN_LIST_VARIABLE] = own;
        if (left !== undefined) {
          expect(existsSync(left)).toBe(false);
        }
        expect(existsSync(list)).toBe(false);
      }
    };
  }

  it("passes a run whose processes removed every folder they listed", () => {
    const finish = runOnce(false);
    expect(finish).not.toThrow();
  });

  it("fails a run that left a folder behind, and removes it", () => {
    const finish = runOnce(true);
    expect(finish).toThrow("left behind");
  });

  it("checks the list once, at the last teardown, when several projects share a run", () => {
    const own = process.env[RUN_LIST_VARIABLE];
    const first = listRunFolders();
    const list = process.env[RUN_LIST_VARIABLE]!;
    const second = listRunFolders();
    const left = bare();
    try {
      expect(process.env[RUN_LIST_VARIABLE]).toBe(list);
      writeFileSync(list, `${left}\n`);
      expect(first).not.toThrow();
      expect(existsSync(list)).toBe(true);
      expect(existsSync(left)).toBe(true);
      expect(second).toThrow("left behind");
      expect(existsSync(left)).toBe(false);
      expect(existsSync(list)).toBe(false);
      expect(process.env[RUN_LIST_VARIABLE]).toBeUndefined();
    } finally {
      rmSync(left, { recursive: true, force: true });
      if (own === undefined) delete process.env[RUN_LIST_VARIABLE];
      else process.env[RUN_LIST_VARIABLE] = own;
    }
  });

  it("ends a run whose setups tear down in either order, each only once", () => {
    const first = listRunFolders();
    const list = process.env[RUN_LIST_VARIABLE]!;
    const second = listRunFolders();
    second();
    second();
    expect(existsSync(list)).toBe(true);
    expect(first).not.toThrow();
    expect(existsSync(list)).toBe(false);
  });

  it("lists the run folder a process makes in the file the run named", async () => {
    const own = process.env[RUN_LIST_VARIABLE];
    const teardown = listRunFolders();
    try {
      const list = process.env[RUN_LIST_VARIABLE]!;
      expect(readFileSync(list, "utf8")).toBe("");
      const folder = await run("");
      expect(readFileSync(list, "utf8").trim()).toBe(dirname(folder));
    } finally {
      teardown();
      if (own === undefined) delete process.env[RUN_LIST_VARIABLE];
      else process.env[RUN_LIST_VARIABLE] = own;
    }
  });
});

describe("a folder that holds a socket", () => {
  it("is made in the short per-user root, listed for the run, and removed at cleanup", () => {
    const own = process.env[RUN_LIST_VARIABLE];
    const teardown = listRunFolders();
    try {
      const list = process.env[RUN_LIST_VARIABLE]!;
      const folder = tempFolder("marfa-short-test-", { short: true });
      expect(dirname(folder)).toBe(socketRoot());
      expect(folder.length + "/control.sock".length).toBeLessThan(103);
      expect(readFileSync(list, "utf8").split("\n")).toContain(folder);
      removeTempFolder(folder);
      expect(existsSync(folder)).toBe(false);
    } finally {
      teardown();
      if (own === undefined) delete process.env[RUN_LIST_VARIABLE];
      else process.env[RUN_LIST_VARIABLE] = own;
    }
  });
});

describe("a run's setup", () => {
  it("removes the run folders and short folders earlier runs left, and keeps a live run's", () => {
    const dead = spawnSync(process.execPath, ["-e", ""]).pid;
    const staleRun = join(
      realpathSync(tmpdir()),
      `marfa-r-${String(dead)}-abc123`,
    );
    const staleShort = join(
      socketRoot(),
      `t-${String(dead)}-marfa-stale-abc123`,
    );
    const liveShort = join(
      socketRoot(),
      `t-${String(process.pid)}-marfa-live-abc123`,
    );
    for (const folder of [staleRun, staleShort, liveShort]) {
      mkdirSync(folder);
    }
    const teardown = listRunFolders();
    try {
      expect(existsSync(staleRun)).toBe(false);
      expect(existsSync(staleShort)).toBe(false);
      expect(existsSync(liveShort)).toBe(true);
    } finally {
      teardown();
      rmSync(liveShort, { recursive: true, force: true });
    }
  });
});
