import { spawn } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  linkSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { pollUntil } from "../../utils/wait.js";

const EARLIER = "8.8.8";
const WAIT_SECONDS = 3;
const COPIED = "Copying the database before an upgrade";

/**
 * Replaces the install's server with one that logs a database copy as the real server does,
 * a line each second, and then serves. `elapsed` gives the time each line carries.
 */
async function copying(install: Supervised, elapsed: number[]): Promise<void> {
  await install.healthy();
  install.service.signal("SIGTERM");
  await install.service.exited;
  const real = join(install.root, "real-server");
  copyFileSync(join(install.programs, "marfa-server"), real);
  const journal = join(install.home, "journal");
  const lines = elapsed
    .map((ms) => {
      const line = JSON.stringify({
        level: "info",
        message: COPIED,
        elapsed_ms: ms,
        bytes: 2_000_000_000,
        written_bytes: ms * 100_000,
        copy: `${install.database}.before-upgrade`,
      });
      return `echo '${line}' | tee -a '${journal}'\nsleep 1\n`;
    })
    .join("");
  install.replace(
    "marfa-server",
    `#!/bin/sh
case "$1" in --version | --can-open) exec '${real}' "$@" ;; esac
${lines}exec '${real}' "$@"
`,
  );
  // Where systemd runs the service, its log is the journal.
  writeFileSync(
    join(install.home, "bin", "journalctl"),
    `#!/bin/sh
case "$*" in *json*) exit 0 ;; esac
cat '${journal}' 2>/dev/null
exit 0
`,
    { mode: 0o755 },
  );
}

async function upgraded(install: Supervised, signal: AbortSignal) {
  const started = join(install.home, "started");
  rmSync(started, { force: true });
  const command = spawn(
    join(install.programs, "marfa"),
    [
      ...["--json", "server", "upgrade", "--dir", install.dir],
      ...["--wait-seconds", String(WAIT_SECONDS)],
    ],
    {
      signal,
      env: {
        PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
        HOME: install.home,
        MARFA_AUTOSTART_ROOT: install.home,
        MARFA_NO_KEYCHAIN: "1",
      },
    },
  );
  let stdout = "";
  let stderr = "";
  command.stdout.setEncoding("utf8").on("data", (part) => (stdout += part));
  command.stderr.setEncoding("utf8").on("data", (part) => (stderr += part));
  const ended = new Promise<number | null>((done, failed) => {
    command.once("error", failed);
    command.once("close", done);
  });
  await pollUntil(
    "the command to start the service",
    () => (existsSync(started) ? true : undefined),
    signal,
  );
  const service = install.run();
  const status = await ended;
  return { status, stdout, stderr, service };
}

const programs = (install: Supervised) =>
  ["marfa", "marfa-server"].map((name) =>
    install.digest(join(install.programs, name)),
  );

describe("marfa server upgrade while the server copies its database", () => {
  it("waits past --wait-seconds while the log shows the copy further on, and ends 0 once the server answers", async ({
    signal,
  }) => {
    const install = await supervised();
    await copying(install, [0, 1000, 2000, 3000, 4000, 5000]);
    const ended = await upgraded(install, signal);
    expect(ended.status, ended.stderr).toBe(0);
    expect(JSON.parse(ended.stdout)).toMatchObject({ runtime: "native" });
  });

  it("stops waiting once the log shows the copy no further on, says that the server still runs, and puts nothing back", async ({
    signal,
  }) => {
    const install = await supervised();
    // The server starts its copy over each second, as one that dies in the middle of it does.
    await copying(install, new Array<number>(12).fill(1000));
    const name = /^MARFA_NAME=(.+)$/m.exec(
      readFileSync(join(install.dir, ".env"), "utf8"),
    )?.[1];
    for (const program of ["marfa", "marfa-server"]) {
      const ran = join(install.programs, `.${program}.ran.${String(name)}`);
      rmSync(ran, { force: true });
      linkSync(join(install.programs, program), ran);
    }
    writeFileSync(`${install.database}.release`, `${EARLIER}\n`);
    const before = programs(install);

    const ended = await upgraded(install, signal);
    expect(ended.status, ended.stderr).toBe(3);
    expect(ended.stderr).toContain("the server is still running");
    expect(ended.stderr).toContain("marfa server status --dir");
    expect(ended.stderr).not.toContain("did not update the database");
    expect(ended.stderr).not.toContain(EARLIER);
    expect(ended.service.running()).toBe(true);
    expect(programs(install)).toEqual(before);

    // The witness that the server was only slow.
    await install.healthy();
  });
});
