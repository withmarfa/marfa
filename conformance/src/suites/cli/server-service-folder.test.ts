import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { ON_MACOS } from "../../utils/platform.js";
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { Cli } from "./harness.js";

function marfaServer(
  install: Supervised,
  command: string[],
  dir: string,
  env: Record<string, string> = {},
) {
  return spawnSync(
    join(install.programs, "marfa"),
    ["server", ...command, "--dir", dir],
    { encoding: "utf8", env: { ...environment(install), ...env } },
  );
}

function environment(install: Supervised): Record<string, string> {
  return {
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    HOME: install.home,
    MARFA_AUTOSTART_ROOT: install.home,
    MARFA_NO_KEYCHAIN: "1",
  };
}

function serviceFile(install: Supervised, name = "marfa"): string {
  return process.platform === "darwin"
    ? join(install.home, `Library/LaunchAgents/so.marfa.server.${name}.plist`)
    : join(install.home, `.config/systemd/user/marfa-${name}.service`);
}

function answering(install: Supervised, answer: string) {
  const marfa = join(install.programs, "marfa");
  const cli = new Cli(marfa, "", undefined, undefined, environment(install));
  return cli.runAtTerminal(
    ["server", "uninstall", "--dir", install.dir],
    answer,
  );
}

/** An install whose service starts at login, so that its file is outside the folder. */
async function stopped(name?: string): Promise<Supervised> {
  const install = await supervised({ autostart: true, name });
  install.service.signal("SIGTERM");
  await install.service.exited;
  expect(existsSync(serviceFile(install, name))).toBe(true);
  return install;
}

// What an uninstall that keeps the data leaves in its folder.
function keptFrom(install: Supervised): string {
  const kept = join(install.root, "kept");
  mkdirSync(kept, { mode: 0o700 });
  for (const name of [".env", "marfa.env"]) {
    copyFileSync(join(install.dir, name), join(kept, name));
  }
  mkdirSync(join(kept, "data"), { mode: 0o700 });
  writeFileSync(join(kept, "data", "marfa.db"), "kept");
  return kept;
}

describe("the folder a service names", () => {
  it("removes the service of a folder that is gone by the command the install gives, and nothing else", async () => {
    const install = await stopped();
    rmSync(install.dir, { recursive: true });
    const refused = marfaServer(install, ["install", "--yes"], install.dir);
    expect(refused.status, refused.stderr).toBe(2);
    expect(refused.stderr).toContain(
      `marfa server uninstall --dir ${install.dir}`,
    );
    expect(refused.stderr).toContain("connect it first");
    expect(existsSync(install.dir)).toBe(false);

    mkdirSync(install.dir);
    const note = join(install.dir, "note.txt");
    writeFileSync(note, "mine");
    const removed = marfaServer(
      install,
      ["uninstall", "--delete-data", "--yes", "--json"],
      install.dir,
    );
    expect(removed.status, removed.stderr).toBe(0);
    expect(JSON.parse(removed.stdout)).toMatchObject({
      name: "marfa",
      service_removed: expect.stringContaining("marfa"),
      dir: install.dir,
      data_deleted: false,
    });
    expect(existsSync(serviceFile(install))).toBe(false);
    expect(existsSync(join(install.home, "started"))).toBe(false);
    expect(readFileSync(note, "utf8")).toBe("mine");
  });

  it("removes the service of the name given with --name", async () => {
    const install = await stopped("work");
    rmSync(install.dir, { recursive: true });
    const unnamed = marfaServer(install, ["uninstall", "--yes"], install.dir);
    expect(unnamed.status, unnamed.stderr).toBe(2);
    expect(existsSync(serviceFile(install, "work"))).toBe(true);
    const removed = marfaServer(
      install,
      ["uninstall", "--name", "work", "--yes"],
      install.dir,
    );
    expect(removed.status, removed.stderr).toBe(0);
    expect(existsSync(serviceFile(install, "work"))).toBe(false);
  });

  it("asks on a terminal before it removes the service of a folder that is gone", async () => {
    const install = await stopped();
    rmSync(install.dir, { recursive: true });
    const kept = await answering(install, "n");
    expect(kept.code, kept.stdout + kept.stderr).toBe(2);
    expect(kept.stdout).toContain("on a disk that isn't connected");
    expect(existsSync(serviceFile(install))).toBe(true);
    const removed = await answering(install, "y");
    expect(removed.code, removed.stdout + removed.stderr).toBe(0);
    expect(existsSync(serviceFile(install))).toBe(false);
  });

  it("removes no service that it did not make", async () => {
    const install = await stopped();
    rmSync(install.dir, { recursive: true });
    const file = serviceFile(install);
    const made = readFileSync(file, "utf8");
    const other = made.replace("MARFA_SERVICE", "ANOTHER_NAME");
    writeFileSync(file, other);
    const refused = marfaServer(install, ["uninstall", "--yes"], install.dir);
    expect(refused.status, refused.stderr).toBe(2);
    expect(refused.stderr).toContain(`names ${install.dir}`);
    expect(readFileSync(file, "utf8")).toBe(other);
    writeFileSync(file, made);
    const removed = marfaServer(install, ["uninstall", "--yes"], install.dir);
    expect(removed.status, removed.stderr).toBe(0);
  });

  it("changes nothing when the service of the name belongs to another folder", async () => {
    const install = await supervised({ autostart: true });
    const service = readFileSync(serviceFile(install), "utf8");
    const untouched = () => {
      expect(readFileSync(serviceFile(install), "utf8")).toBe(service);
      expect(existsSync(join(install.home, "started"))).toBe(true);
    };
    const empty = join(install.root, "empty");
    mkdirSync(empty, { mode: 0o700 });
    const nothing = marfaServer(install, ["uninstall", "--yes"], empty);
    expect(nothing.status, nothing.stderr).toBe(2);
    expect(nothing.stderr).toContain(`names ${install.dir}`);
    untouched();

    const kept = keptFrom(install);
    const settings = readFileSync(join(kept, ".env"), "utf8");
    for (const command of [
      ["install", "--yes"],
      ["start"],
      ["stop"],
      ["restart"],
      ["upgrade"],
      ["uninstall", "--yes"],
    ]) {
      const refused = marfaServer(install, command, kept);
      expect(refused.status, `${command[0]}: ${refused.stderr}`).toBe(2);
      expect(refused.stderr, command[0]).toContain(install.dir);
      expect(readFileSync(join(kept, ".env"), "utf8")).toBe(settings);
      untouched();
    }
    await install.healthy();
    const witness = marfaServer(install, ["stop"], install.dir);
    expect(existsSync(join(install.home, "started")), witness.stderr).toBe(
      false,
    );
  });

  it("deletes only the kept data of a folder whose name another install holds", async () => {
    const install = await supervised({ autostart: true });
    await install.healthy();
    const service = readFileSync(serviceFile(install), "utf8");
    const programs = join(install.programs, ".marfa-server.ran.marfa");
    await expect.poll(() => existsSync(programs)).toBe(true);
    const kept = keptFrom(install);

    const said = marfaServer(install, ["uninstall", "--yes"], kept);
    expect(said.status, said.stderr).toBe(2);
    expect(said.stderr).toContain("already uninstalled");
    expect(said.stderr).toContain(join(kept, "data"));
    expect(existsSync(join(kept, "data", "marfa.db"))).toBe(true);

    const deleted = marfaServer(
      install,
      ["uninstall", "--delete-data", "--yes"],
      kept,
    );
    expect(deleted.status, deleted.stderr).toBe(0);
    expect(deleted.stdout).toContain(`names ${install.dir}, alone`);
    expect(existsSync(kept)).toBe(false);
    expect(readFileSync(serviceFile(install), "utf8")).toBe(service);
    expect(existsSync(join(install.home, "started"))).toBe(true);
    expect(existsSync(programs)).toBe(true);
    expect(existsSync(install.database)).toBe(true);
    await install.healthy();
  });

  it(
    "refuses a Docker install or uninstall under a name another folder's agent holds",
    ON_MACOS,
    async () => {
      const install = await stopped();
      const log = join(install.root, "docker.log");
      const docker = join(install.root, "docker");
      writeFileSync(docker, `#!/bin/sh\necho "$*" >> '${log}'\n`, {
        mode: 0o755,
      });
      const dir = join(install.root, "container");
      mkdirSync(dir, { mode: 0o700 });
      const run = (command: string[]) =>
        marfaServer(install, command, dir, { MARFA_DOCKER: docker });
      const called = () => (existsSync(log) ? readFileSync(log, "utf8") : "");

      const installing = run([
        "install",
        "--docker",
        "--release",
        "0.0.92",
        "--access",
        "local",
        "--yes",
      ]);
      expect(installing.status, installing.stderr).toBe(2);
      expect(installing.stderr).toContain(install.dir);
      expect(existsSync(join(dir, ".env"))).toBe(false);

      const settings = [
        "MARFA_NAME=marfa",
        "MARFA_RELEASE=0.0.92",
        "MARFA_PORT=8600",
        "MARFA_ACCESS=local",
        "MARFA_RUNTIME=docker",
        "",
      ].join("\n");
      writeFileSync(join(dir, ".env"), settings);
      const uninstalling = run(["uninstall", "--yes"]);
      expect(uninstalling.status, uninstalling.stderr).toBe(2);
      expect(uninstalling.stderr).toContain(install.dir);
      expect(called()).not.toContain("down");

      rmSync(serviceFile(install));
      const witness = run(["uninstall", "--yes"]);
      expect(witness.status, witness.stderr).toBe(0);
      expect(called()).toContain("down");
    },
  );
});
