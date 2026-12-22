import { execFile } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { ON_MACOS } from "../../utils/platform.js";
import { processAlive } from "../../utils/server-process.js";
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { pollUntil } from "../../utils/wait.js";

// The waits of 15 seconds are shortened through the variables a debug build of `marfa` reads (`TARGET-INTERFACE.md`).

function stop(
  install: Supervised,
  env: Record<string, string> = {},
): Promise<{ code: unknown; stderr: string }> {
  return new Promise((done) => {
    execFile(
      join(install.programs, "marfa"),
      ["server", "stop", "--dir", install.dir],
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
    "names a server the service left running, and returns 0 only once it has ended",
    ON_MACOS,
    async () => {
      const install = await supervised();
      install.service.signal("SIGKILL");
      await install.service.exited;
      await install.healthy();

      const refused = await stop(install, { MARFA_TEST_SERVER_END_MS: "1000" });
      expect(refused.code, refused.stderr).toBe(3);
      const server = Number(/process (\d+)/.exec(refused.stderr)?.[1]);
      expect(processAlive(server), refused.stderr).toBe(true);

      const stopping = stop(install);
      process.kill(server, "SIGTERM");
      const stopped = await stopping;
      expect(stopped.code, stopped.stderr).toBe(0);
      expect(processAlive(server)).toBe(false);
      await expect(fetch(`${install.apiUrl}/health`)).rejects.toThrow();
    },
  );
});
