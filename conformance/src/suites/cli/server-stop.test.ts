import { execFile, execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { ON_MACOS } from "../../utils/platform.js";
import { processAlive } from "../../utils/server-process.js";
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { pollUntil } from "../../utils/wait.js";

// The waits of 15 seconds are shortened through the variables a debug build of `marfa` reads (`TARGET-INTERFACE.md`).

function marfaServer(
  install: Supervised,
  command: string[],
  env: Record<string, string> = {},
): Promise<{ code: unknown; stderr: string }> {
  return new Promise((done) => {
    execFile(
      join(install.programs, "marfa"),
      ["server", ...command, "--dir", install.dir],
      {
        env: {
          PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
          HOME: install.home,
          MARFA_AUTOSTART_ROOT: install.home,
          MARFA_NO_KEYCHAIN: "1",
          ...env,
        },
      },
      (error, _stdout, stderr) => done({ code: error?.code ?? 0, stderr }),
    );
  });
}

/** Kills `marfa server run` alone and gives the process ID of the server it leaves. */
async function leftRunning(install: Supervised): Promise<number> {
  install.service.signal("SIGKILL");
  await install.service.exited;
  await install.healthy();
  const { port } = new URL(install.apiUrl);
  const listening = ["-nP", "-t", `-iTCP:${port}`, "-sTCP:LISTEN"];
  const server = Number(execFileSync("/usr/sbin/lsof", listening));
  expect(processAlive(server)).toBe(true);
  return server;
}

describe("stopping a native server", () => {
  it("ends a server that outlives the grace of a stop", async ({ signal }) => {
    const install = await supervised();
    install.service.signal("SIGTERM");
    await install.service.exited;
    const deaf = join(install.root, "deaf");
    install.replace(
      "marfa-server",
      `#!/bin/sh
case "$1" in
--version) echo 'marfa-server 0.0.0' ; exit 0 ;;
esac
trap '' TERM
echo $$ > '${deaf}'
while :; do sleep 0.1; done
`,
    );
    const run = install.run({ env: { MARFA_TEST_STOP_GRACE_MS: "1000" } });
    const server = await pollUntil(
      "the server to run",
      () =>
        (existsSync(deaf) && Number(readFileSync(deaf, "utf8"))) || undefined,
      signal,
    );
    expect(processAlive(server)).toBe(true);
    run.signal("SIGTERM");
    expect(await run.exited, run.said()).toBe(137);
    expect(processAlive(server)).toBe(false);
  });

  it(
    "asks a server the service left running to end, and returns 0 once it has",
    ON_MACOS,
    async () => {
      const install = await supervised();
      const server = await leftRunning(install);

      const stopped = await marfaServer(install, ["stop"]);
      expect(stopped.code, stopped.stderr).toBe(0);
      expect(processAlive(server)).toBe(false);
      await expect(fetch(`${install.apiUrl}/health`)).rejects.toThrow();
    },
  );

  it(
    "names a server that does not end, and starts no other beside it",
    ON_MACOS,
    async () => {
      const install = await supervised();
      const server = await leftRunning(install);
      const loaded = join(install.home, "started");
      expect(existsSync(loaded)).toBe(true);
      process.kill(server, "SIGSTOP");

      const wait = { MARFA_TEST_SERVER_END_MS: "1000" };
      for (const command of ["upgrade", "stop"]) {
        const refused = await marfaServer(install, [command], wait);
        expect(refused.code, refused.stderr).toBe(3);
        expect(refused.stderr).toContain(`process ${server}`);
        expect(processAlive(server), refused.stderr).toBe(true);
        expect(existsSync(loaded), `${command} started another`).toBe(false);
      }

      process.kill(server, "SIGCONT");
      const stopped = await marfaServer(install, ["stop"]);
      expect(stopped.code, stopped.stderr).toBe(0);
      expect(processAlive(server)).toBe(false);
    },
  );
});
