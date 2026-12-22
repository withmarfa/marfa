import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
} from "node:fs";
import { once } from "node:events";
import { dirname, join } from "node:path";
import { describe, expect, it } from "vitest";
import { ON_MACOS } from "../../utils/platform.js";
import { processAlive } from "../../utils/server-process.js";
import { supervised } from "../../utils/supervised-install.js";
import { stopChildAtCleanup, tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";

const COPY = join("Library", "Application Support", "Marfa", "marfa");

function copyIn(home: string): string {
  const copy = join(home, COPY);
  mkdirSync(dirname(copy), { recursive: true });
  copyFileSync(process.env.MARFA_DEVICE_BIN!, copy);
  return copy;
}

/** Starts, by the copy, a shell that has run `script` once the answer is given. */
async function started(
  script: string,
  signal: AbortSignal,
  env: Record<string, string> = {},
): Promise<{ copy: ChildProcess; program: number }> {
  const home = tempFolder("one-program-");
  const ready = join(home, "ready");
  const copy = spawn(
    copyIn(home),
    [
      "/bin/sh",
      "-c",
      `${script}; echo $$ > '${ready}'; while :; do sleep 0.05; done`,
    ],
    { env: { PATH: "/usr/bin:/bin", ...env }, stdio: "ignore" },
  );
  stopChildAtCleanup(copy);
  const program = await pollUntil(
    "the program to run",
    () =>
      (existsSync(ready) && Number(readFileSync(ready, "utf8"))) || undefined,
    signal,
  );
  return { copy, program };
}

describe("the program launchd starts", ON_MACOS, () => {
  it("ends as the program it started ends, and passes a stop on to it", async ({
    signal,
  }) => {
    const copy = copyIn(tempFolder("one-program-"));
    const status = (script: string) =>
      spawnSync(copy, ["/bin/sh", "-c", script]).status;
    expect(status("exit 0")).toBe(0);
    expect(status("exit 3")).toBe(3);
    expect(status("kill -KILL $$")).toBe(137);

    for (const sent of ["SIGTERM", "SIGINT", "SIGHUP"] as const) {
      const run = await started(`trap 'exit 4' ${sent.slice(3)}`, signal);
      const ended = once(run.copy, "exit");
      run.copy.kill(sent);
      expect(await ended, sent).toEqual([4, null]);
      expect(processAlive(run.program), sent).toBe(false);
    }
  });

  it("kills a program that outlives the grace of a stop", async ({
    signal,
  }) => {
    const run = await started("trap '' TERM", signal, {
      MARFA_TEST_LAUNCHER_GRACE_MS: "1000",
    });
    const ended = once(run.copy, "exit");
    run.copy.kill("SIGTERM");
    expect(await ended).toEqual([137, null]);
    expect(processAlive(run.program)).toBe(false);
  });

  it("starts a native install by the copy of marfa in the home directory, and uninstall removes the copy", async () => {
    const install = await supervised();
    const copy = join(install.home, COPY);
    expect(existsSync(copy)).toBe(true);
    const agent = readdirSync(install.dir).find((name) =>
      name.endsWith(".plist"),
    )!;
    const { stdout } = spawnSync(
      "plutil",
      [
        "-extract",
        "ProgramArguments",
        "json",
        "-o",
        "-",
        join(install.dir, agent),
      ],
      { encoding: "utf8" },
    );
    expect(JSON.parse(stdout)).toEqual([
      copy,
      join(install.programs, "marfa"),
      "server",
      "run",
      "--dir",
      install.dir,
    ]);
    install.service.signal("SIGTERM");
    await install.service.exited;
    const removed = spawnSync(
      join(install.programs, "marfa"),
      ["server", "uninstall", "--dir", install.dir, "--yes"],
      {
        encoding: "utf8",
        env: {
          PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
          HOME: install.home,
          MARFA_AUTOSTART_ROOT: install.home,
          MARFA_NO_KEYCHAIN: "1",
        },
      },
    );
    expect(removed.status, removed.stderr).toBe(0);
    expect(existsSync(copy)).toBe(false);
  });
});
