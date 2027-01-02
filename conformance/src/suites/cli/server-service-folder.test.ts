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
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { Cli } from "./harness.js";

function marfaServer(install: Supervised, command: string[], dir: string) {
  return spawnSync(
    join(install.programs, "marfa"),
    ["server", ...command, "--dir", dir],
    { encoding: "utf8", env: environment(install) },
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

function serviceFile(install: Supervised): string {
  return process.platform === "darwin"
    ? join(install.home, "Library/LaunchAgents/so.marfa.server.marfa.plist")
    : join(install.home, ".config/systemd/user/marfa-marfa.service");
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
async function stopped(): Promise<Supervised> {
  const install = await supervised({ autostart: true });
  install.service.signal("SIGTERM");
  await install.service.exited;
  expect(existsSync(serviceFile(install))).toBe(true);
  return install;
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
    const kept = join(install.root, "kept");
    mkdirSync(kept, { mode: 0o700 });
    const nothing = marfaServer(install, ["uninstall", "--yes"], kept);
    expect(nothing.status, nothing.stderr).toBe(2);
    expect(nothing.stderr).toContain(`names ${install.dir}`);
    untouched();

    // What an uninstall that keeps the data leaves in its folder.
    for (const name of [".env", "marfa.env"]) {
      copyFileSync(join(install.dir, name), join(kept, name));
    }
    const settings = readFileSync(join(kept, ".env"), "utf8");
    for (const command of [
      ["install", "--yes"],
      ["start"],
      ["stop"],
      ["restart"],
      ["upgrade"],
      ["uninstall", "--delete-data", "--yes"],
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
});
