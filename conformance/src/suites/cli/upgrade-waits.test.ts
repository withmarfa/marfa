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
import {
  OLD_RELEASE,
  supervised,
  type Started,
  type Supervised,
} from "../../utils/supervised-install.js";
import { pollUntil } from "../../utils/wait.js";

// The install's programs report `OLD_RELEASE`, so that is the release an upgrade moves it to here.
const TARGET = OLD_RELEASE;
const EARLIER = "8.8.8";
const OTHER = "7.7.7";
const WAIT_SECONDS = 3;
const COPIED = "Copying the database before an upgrade";
const HELD = "held";
const RESTART_MARK = "not started again\n";

interface Line {
  ms: number;
  /** Which try at the upgrade logs the line. */
  attempt?: number;
}

const go = (install: Supervised) => join(install.home, "go");
const started = (install: Supervised) => join(install.home, "started");

/**
 * Replaces the install's server with one that logs a database copy as the real server does,
 * a line each second, and then serves. It logs nothing at `HELD` until the test lets it go.
 */
async function copying(
  install: Supervised,
  steps: (Line | typeof HELD)[],
  release = TARGET,
): Promise<void> {
  await install.healthy();
  install.service.signal("SIGTERM");
  await install.service.exited;
  const real = join(install.root, "real-server");
  copyFileSync(join(install.programs, "marfa-server"), real);
  const journal = join(install.home, "journal");
  const script = steps
    .map((step) => {
      if (step === HELD) {
        return `while [ ! -e '${go(install)}' ]; do sleep 0.1; done\n`;
      }
      const line = JSON.stringify({
        level: "info",
        message: COPIED,
        release,
        began_at: `2026-01-01T00:00:${String(step.attempt ?? 0).padStart(2, "0")}.000Z`,
        elapsed_ms: step.ms,
        bytes: 2_000_000_000,
        written_bytes: step.ms * 100_000,
        copy: `${install.database}.before-upgrade`,
      });
      return `echo '${line}' | tee -a '${journal}'\nsleep 1\n`;
    })
    .join("");
  install.replace(
    "marfa-server",
    `#!/bin/sh
case "$1" in --version | --can-open) exec '${real}' "$@" ;; esac
${script}exec '${real}' "$@"
`,
  );
  writeFileSync(`${install.database}.release`, `${EARLIER}\n`);
  // Where systemd runs the service, its log is the journal, which a command reads from where it stood when it began.
  writeFileSync(
    join(install.home, "bin", "journalctl"),
    `#!/bin/sh
[ -e '${journal}' ] || exit 0
for word in "$@"; do
  case "$word" in
  --output=json)
    printf '{"__CURSOR":"%s"}\\n' "$(($(wc -l < '${journal}')))"
    exit 0
    ;;
  --after-cursor=*) exec tail -n "+$((\${word#--after-cursor=} + 1))" '${journal}' ;;
  esac
done
exec cat '${journal}'
`,
    { mode: 0o755 },
  );
}

function marfa(install: Supervised, args: string[], signal: AbortSignal) {
  const command = spawn(join(install.programs, "marfa"), args, {
    signal,
    env: {
      PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
      HOME: install.home,
      MARFA_AUTOSTART_ROOT: install.home,
      MARFA_NO_KEYCHAIN: "1",
    },
  });
  let stdout = "";
  let stderr = "";
  command.stdout.setEncoding("utf8").on("data", (part) => (stdout += part));
  command.stderr.setEncoding("utf8").on("data", (part) => (stderr += part));
  return new Promise<{ status: number | null; stdout: string; stderr: string }>(
    (done, failed) => {
      command.once("error", failed);
      command.once("close", (status) => done({ status, stdout, stderr }));
    },
  );
}

const waiting = (install: Supervised, command: string, signal: AbortSignal) =>
  marfa(
    install,
    [
      ...["--json", "server", command, "--dir", install.dir],
      ...["--wait-seconds", String(WAIT_SECONDS)],
    ],
    signal,
  );

async function upgraded(install: Supervised, signal: AbortSignal) {
  rmSync(started(install), { force: true });
  const command = waiting(install, "upgrade", signal);
  await pollUntil(
    "the command to start the service",
    () => (existsSync(started(install)) ? true : undefined),
    signal,
  );
  const service = install.run();
  return { ...(await command), service };
}

/** Holds an upgrade in the middle of its copy, after the command that began it stopped waiting. */
async function heldUpgrade(
  install: Supervised,
  signal: AbortSignal,
  release = TARGET,
): Promise<Started> {
  await copying(
    install,
    [{ ms: 1000 }, HELD, { ms: 20_000 }, { ms: 30_000 }],
    release,
  );
  const { status, stderr, service } = await upgraded(install, signal);
  expect(status, stderr).toBe(3);
  // The stand-in service manager writes this file again on every start.
  writeFileSync(started(install), RESTART_MARK);
  return service;
}

function expectNotRestarted(install: Supervised, service: Started): void {
  expect(service.running(), service.said()).toBe(true);
  expect(readFileSync(started(install), "utf8")).toBe(RESTART_MARK);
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
    await copying(
      install,
      [0, 1000, 2000, 3000, 4000, 5000].map((ms) => ({ ms })),
    );
    const ended = await upgraded(install, signal);
    expect(ended.status, ended.stderr).toBe(0);
    expect(JSON.parse(ended.stdout)).toMatchObject({ runtime: "native" });
  });

  it("stops waiting once the log shows the copy no further on, says that the server still runs, and puts nothing back", async ({
    signal,
  }) => {
    const install = await supervised();
    await copying(install, [{ ms: 1000 }, HELD]);
    const name = /^MARFA_NAME=(.+)$/m.exec(
      readFileSync(join(install.dir, ".env"), "utf8"),
    )?.[1];
    for (const program of ["marfa", "marfa-server"]) {
      const ran = join(install.programs, `.${program}.ran.${String(name)}`);
      rmSync(ran, { force: true });
      linkSync(join(install.programs, program), ran);
    }
    const before = programs(install);

    const ended = await upgraded(install, signal);
    expect(ended.status, ended.stderr).toBe(3);
    expect(ended.stderr).toContain("the server is still running");
    expect(ended.stderr).toContain("marfa server status --dir");
    expect(ended.stderr).not.toContain("began its upgrade again");
    expect(ended.stderr).not.toContain("did not update the database");
    expect(ended.stderr).not.toContain(EARLIER);
    expect(ended.service.running()).toBe(true);
    expect(programs(install)).toEqual(before);

    // The witness that the server was only slow.
    writeFileSync(go(install), "");
    await install.healthy();
  });

  it("stops waiting for a server that begins its copy again and again, and says how often it did", async ({
    signal,
  }) => {
    const install = await supervised();
    await copying(install, [
      ...[0, 1, 2].map((attempt) => ({ ms: 1000 - attempt, attempt })),
      HELD,
    ]);
    const ended = await upgraded(install, signal);
    expect(ended.status, ended.stderr).toBe(3);
    expect(ended.stderr).toContain("began its upgrade again 2 times");
    expect(ended.stderr).not.toContain("Leave it running");
  });

  it("joins the wait for the upgrade that is under way, in upgrade and in start, and starts nothing again", async ({
    signal,
  }) => {
    const install = await supervised();
    const service = await heldUpgrade(install, signal);

    const start = await waiting(install, "start", signal);
    expect(start.status, start.stderr).toBe(3);
    expect(start.stderr).toContain("the server is still running");
    expect(start.stderr).not.toContain("marfa server upgrade");
    expect(start.stderr).toContain("logged nothing since this command began");
    expectNotRestarted(install, service);

    const again = waiting(install, "upgrade", signal);
    writeFileSync(go(install), "");
    const ended = await again;
    expect(ended.status, ended.stderr).toBe(0);
    expect(JSON.parse(ended.stdout)).toMatchObject({
      from: EARLIER,
      release: TARGET,
    });
    expectNotRestarted(install, service);
  });

  it("refuses an upgrade to another release than the one that upgrades the database, names that one, and changes nothing", async ({
    signal,
  }) => {
    const install = await supervised();
    const service = await heldUpgrade(install, signal, OTHER);
    const before = programs(install);
    const ended = await waiting(install, "upgrade", signal);
    expect(ended.status, ended.stderr).toBe(3);
    expect(ended.stderr).toContain(`${OTHER} is upgrading the database`);
    expect(ended.stderr).toContain("marfa server stop --dir");
    expect(programs(install)).toEqual(before);
    expectNotRestarted(install, service);
  });

  it("says in marfa server status how far the upgrade is, and advises no upgrade until the server answers", async ({
    signal,
  }) => {
    const install = await supervised();
    await heldUpgrade(install, signal);
    const args = ["server", "status", "--dir", install.dir];
    const said = await marfa(install, args, signal);
    expect(said.status, said.stderr).toBe(0);
    expect(said.stdout).toContain("running, upgrading its database");
    expect(said.stdout).toContain("100 MB of 2.0 GB");
    expect(said.stdout).not.toContain("marfa server upgrade");
    const report = async () =>
      JSON.parse(
        (await marfa(install, ["--json", ...args], signal)).stdout,
      ) as Record<string, unknown>;
    expect(await report()).toMatchObject({
      answering: false,
      upgrade: {
        release: TARGET,
        step: "copy",
        elapsed_ms: 1000,
        bytes: 2_000_000_000,
        written_bytes: 100_000_000,
      },
    });

    writeFileSync(go(install), "");
    await install.healthy();
    expect(await report()).toMatchObject({ answering: true, upgrade: null });
  });
});
