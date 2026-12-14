import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  linkSync,
  mkdirSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  supervised,
  type Started,
  type Supervised,
} from "../../utils/supervised-install.js";

// The install starts on an earlier release, which the real programs stand in for by reporting
// another one, and the install script then replaces them with a release that refuses the database.
const EARLIER = "8.8.8";
const OTHER = "7.7.7";

function program(path: string, text: string): void {
  rmSync(path, { force: true });
  writeFileSync(path, text, { mode: 0o755 });
  chmodSync(path, 0o755);
}

function reporting(install: Supervised, release: string) {
  const real = join(install.root, `real-${release}`);
  mkdirSync(real, { recursive: true });
  copyFileSync(join(install.programs, "marfa-server"), join(real, "server"));
  const port = new URL(install.apiUrl).port;
  return {
    server: `#!/bin/sh
case "$1" in
--version) echo 'marfa-server ${release}' ; exit 0 ;;
esac
MARFA_TEST_RELEASE=${release} exec '${join(real, "server")}' "$@"
`,
    marfa: `#!/bin/sh
case "$*" in
--version) echo 'marfa ${release}' ;;
"server run --dir "*)
  while IFS= read -r line; do
    case "$line" in [A-Z]*=*) export "$line" ;; esac
  done < "$4/marfa.env"
  export MARFA_PORT=${port} MARFA_LISTEN_HOST=127.0.0.1
  export MARFA_DATABASE_PATH="$4/data/marfa.db" MARFA_BLOB_PATH="$4/data/blobs"
  export MARFA_CONTROL_SOCKET="$4/data/control/marfa.sock" MARFA_INSTALL_DIR="$4"
  exec "$(dirname "$0")/marfa-server" ;;
*) exit 64 ;;
esac
`,
  };
}

async function onTheEarlierRelease(install: Supervised): Promise<Started> {
  await install.healthy();
  const real = join(install.root, "real-marfa");
  copyFileSync(join(install.programs, "marfa"), real);
  const earlier = reporting(install, EARLIER);
  install.service.signal("SIGTERM");
  await install.service.exited;
  install.replace("marfa-server", earlier.server);
  install.replace("marfa", earlier.marfa);
  const running = install.run();
  await install.healthy();
  expect(await served(install)).toBe(EARLIER);
  return running;
}

/** What the install script does: keeps what it replaces, then puts the refusing release in place. */
function installRefusingRelease(install: Supervised, kept?: string): void {
  for (const name of ["marfa", "marfa-server"]) {
    linkSync(
      join(install.programs, name),
      join(install.programs, `.${name}.replaced`),
    );
  }
  if (kept !== undefined) {
    const other = reporting(install, kept);
    program(join(install.programs, ".marfa-server.replaced"), other.server);
    program(join(install.programs, ".marfa.replaced"), other.marfa);
  }
  install.replace(
    "marfa-server",
    `#!/bin/sh
case "$1" in
--version) echo 'marfa-server 0.0.0' ; exit 0 ;;
--can-open) echo 'this release will not open the database' >&2 ; exit 78 ;;
esac
exit 64
`,
  );
  rmSync(join(install.programs, "marfa"));
  copyFileSync(
    join(install.root, "real-marfa"),
    join(install.programs, "marfa"),
  );
  chmodSync(join(install.programs, "marfa"), 0o755);
}

function upgrade(install: Supervised) {
  return spawnSync(
    join(install.programs, "marfa"),
    ["server", "upgrade", "--dir", install.dir, "--wait-seconds", "5"],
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
}

async function served(install: Supervised): Promise<string> {
  const answer = await fetch(`${install.apiUrl}/`);
  return ((await answer.json()) as { version: string }).version;
}

const kept = (install: Supervised) =>
  readdirSync(install.programs).filter((name) => name.endsWith(".replaced"));

describe("an upgrade to a release that refuses the database", () => {
  it("puts back the programs the install script kept, and the server starts on them again", async () => {
    const install = await supervised();
    const earlier = await onTheEarlierRelease(install);
    const marfa = install.digest(join(install.programs, "marfa"));
    const server = install.digest(join(install.programs, "marfa-server"));
    installRefusingRelease(install);
    expect(install.digest(join(install.programs, "marfa-server"))).not.toBe(
      server,
    );

    const refused = upgrade(install);
    expect(refused.status, refused.stderr).toBe(3);
    expect(refused.stderr).toContain(
      `The install script kept the programs ${EARLIER} ran, and they are back in place`,
    );
    expect(install.digest(join(install.programs, "marfa"))).toBe(marfa);
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(server);
    expect(kept(install)).toEqual([]);

    earlier.signal("SIGTERM");
    await earlier.exited;
    install.run();
    await install.healthy();
    expect(await served(install)).toBe(EARLIER);
  });

  it("leaves kept programs of another release where they are, and says how to put the earlier release back", async () => {
    const install = await supervised();
    await onTheEarlierRelease(install);
    installRefusingRelease(install, OTHER);
    const marfa = install.digest(join(install.programs, "marfa"));

    const refused = upgrade(install);
    expect(refused.status, refused.stderr).toBe(3);
    expect(refused.stderr).toContain(
      "The programs the install script kept were left where they are",
    );
    expect(refused.stderr).toContain(`MARFA_VERSION=${EARLIER}`);
    expect(install.digest(join(install.programs, "marfa"))).toBe(marfa);
    expect(kept(install).sort()).toEqual([
      ".marfa-server.replaced",
      ".marfa.replaced",
    ]);
  });

  it("leaves the kept programs where they are while another install on the same programs ran another release", async () => {
    const install = await supervised();
    await onTheEarlierRelease(install);
    installRefusingRelease(install);
    // Another install whose launchd agent runs the same programs, and last ran another release.
    const other = join(install.root, "other");
    mkdirSync(join(other, "data"), { recursive: true });
    writeFileSync(join(other, "data", "marfa.db.release"), `${OTHER}\n`);
    const agents = join(install.home, "Library", "LaunchAgents");
    mkdirSync(agents, { recursive: true });
    writeFileSync(
      join(agents, "so.marfa.server.other.plist"),
      `<plist><dict><key>ProgramArguments</key><array><string>${join(install.programs, "marfa")}</string><string>server</string><string>run</string><string>--dir</string><string>${other}</string></array></dict></plist>\n`,
    );
    const marfa = install.digest(join(install.programs, "marfa"));

    const refused = upgrade(install);
    expect(refused.status, refused.stderr).toBe(3);
    expect(refused.stderr).toContain(
      `The programs the install script kept were left where they are, because the install in ${realpathSync(other)} runs the same programs and last ran ${OTHER}.`,
    );
    expect(refused.stderr).toContain(`MARFA_VERSION=${EARLIER}`);
    expect(install.digest(join(install.programs, "marfa"))).toBe(marfa);
    expect(kept(install).sort()).toEqual([
      ".marfa-server.replaced",
      ".marfa.replaced",
    ]);
  });

  it("leaves the kept programs where they are while the server's own update is under way", async () => {
    const install = await supervised();
    await onTheEarlierRelease(install);
    installRefusingRelease(install);
    const update = join(install.dir, "data", "update");
    mkdirSync(update, { recursive: true });
    writeFileSync(
      join(update, "pending.json"),
      JSON.stringify({
        from: EARLIER,
        to: "9.9.9",
        schema: null,
        starts: 0,
        programs: install.programs,
      }),
    );
    const marfa = install.digest(join(install.programs, "marfa"));

    const refused = upgrade(install);
    expect(refused.status, refused.stderr).toBe(3);
    expect(refused.stderr).toContain(
      "The programs the install script kept were left where they are, because the server has an update of its own programs under way",
    );
    expect(refused.stderr).toContain(`MARFA_VERSION=${EARLIER}`);
    expect(install.digest(join(install.programs, "marfa"))).toBe(marfa);
    expect(kept(install).sort()).toEqual([
      ".marfa-server.replaced",
      ".marfa.replaced",
    ]);
  });
});
