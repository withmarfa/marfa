import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import {
  cpSync,
  existsSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY, everythingClient } from "../../utils/own-blob-server.js";
import { Cli, requireBinary } from "./harness.js";
import type { ItemEnvelope } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

let origin: FreshServer | undefined;
let target: FreshServer | undefined;
let root: string;

beforeAll(async () => {
  origin = await bootFreshServer("cli-folder-instance-origin", DISK_ONLY);
  root = tempFolder("marfa-cli-folder-instance-");
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await origin?.stop();
  await target?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Listed {
  data: Array<{
    id: string;
    type: string;
    properties: { title?: string; body?: string };
  }>;
}

const note = (title: string, body: string): string =>
  `---\ntitle: ${title}\n---\n${body}\n`;

describe("a directory whose server is now another instance", () => {
  it("sends a directory's unsent changes to the instance a backup was restored into, with marfa commands alone and no item twice", async () => {
    const registry = join(root, "registry", "folders.json");
    const dir = join(root, "Home");
    const aside = join(root, "Home.before-restore");
    const binary = requireBinary();
    const first = new Cli(binary, origin!.apiUrl, origin!.workingKey).withEnv({
      MARFA_FOLDER_REGISTRY: registry,
    });

    const made = await first.json<ItemEnvelope>([
      "folders",
      "create",
      "--title",
      "Home",
      "--query",
      JSON.stringify({ types: ["core.note"] }),
    ]);
    const folder = made.item.id;
    await first.json(["folders", "add", dir, "--folder", folder, "--yes"]);
    writeFileSync(join(dir, "Packing list.md"), note("Packing list", "socks"));
    writeFileSync(join(dir, "Plan.md"), note("Plan", "first"));
    writeFileSync(join(dir, "Unchanged.md"), note("Unchanged", "as it was"));
    writeFileSync(join(dir, "Dropped.md"), note("Dropped", "not wanted"));
    writeFileSync(join(dir, "Late.md"), note("Late", "in the backup"));
    expect((await first.run(["folders", "push", dir])).code).toBe(0);
    const backup = await (await everythingClient(origin!)).exportArchive();
    expect(backup.status).toBe(200);
    const archive = join(root, "backup.tar");
    writeFileSync(archive, backup.data);
    // Sent after the backup was made, so the new instance lacks it, and no
    // queue holds it.
    writeFileSync(join(dir, "Late.md"), note("Late", "sent after the backup"));
    expect((await first.run(["folders", "push", dir])).code).toBe(0);

    const port = new URL(origin!.apiUrl).port;
    await origin!.stop();
    origin = undefined;
    const packing = readFileSync(join(dir, "Packing list.md"), "utf8").replace(
      "socks",
      "socks\nboots",
    );
    writeFileSync(join(dir, "Packing list.md"), packing);
    writeFileSync(join(dir, "Plan.md"), "first\nand second\n");
    writeFileSync(join(dir, "New idea.md"), note("New idea", "brand new"));
    rmSync(join(dir, "Dropped.md"));
    const unsent = await first.run(["folders", "push", dir]);
    expect(unsent.code, unsent.stderr).toBe(3);

    target = await bootFreshServer("cli-folder-instance-target", {
      ...DISK_ONLY,
      MARFA_PORT: port,
    });
    expect(target.apiUrl).toBe(first.url);
    const restored = await new Cli(binary, target.apiUrl, undefined)
      .viaSocket(target.controlSocket)
      .run(["restore", archive]);
    expect(restored.code, restored.stderr).toBe(0);
    const cli = new Cli(binary, target.apiUrl, target.workingKey).withEnv({
      MARFA_FOLDER_REGISTRY: registry,
    });

    const stopped = await cli.refused(["folders", "push", dir]);
    expect(JSON.stringify(stopped.envelope)).toContain("instance_changed");
    const files = (): Record<string, string> =>
      Object.fromEntries(
        readdirSync(dir)
          .filter((name) => name !== ".marfa")
          .map((name) => [name, readFileSync(join(dir, name), "utf8")]),
      );
    const before = files();
    // The witness: the edits the server never received are in the files.
    expect(before["Packing list.md"]).toContain("boots");
    expect(before["Plan.md"]).toContain("and second");
    expect(before["New idea.md"]).toContain("brand new");

    const removed = await cli.run(["folders", "remove", dir]);
    expect(removed.code, removed.stderr).toBe(0);
    expect(removed.stdout).toMatch(/[1-9]\d* write\(s\) could not be sent/);
    const lines = removed.stdout.split("\n");
    for (const line of [
      "  deleted  Dropped.md",
      "  new      New idea.md",
      "  changed  Packing list.md",
      "  changed  Plan.md",
    ]) {
      expect(lines, removed.stdout).toContain(line);
    }
    expect(removed.stdout).not.toContain("Unchanged.md");
    expect(removed.stdout).not.toContain("Late.md");
    expect(removed.stdout).toContain(
      "A file that differs but is not named above may hold a change this folder sent whose delivery the new instance never confirmed",
    );
    expect(removed.stdout).toContain(
      "Nothing is overwritten: a file whose text the new instance never held becomes a conflicted copy beside its item, to compare there.",
    );
    expect(removed.stdout).not.toContain("Compare the moved directory");
    expect(removed.stdout).toContain(
      `until \`marfa folders status ${dir}\` shows nothing waiting`,
    );
    expect(removed.stdout).toContain(
      `The changes to changed, new and moved files stay in the files in ${dir}`,
    );
    const command = `marfa folders add ${dir} --folder ${folder}`;
    expect(removed.stdout).toContain(command);
    expect(existsSync(join(dir, ".marfa", "core.sqlite"))).toBe(false);
    expect(files()).toEqual(before);

    renameSync(dir, aside);
    await cli.json(["folders", "add", dir, "--folder", folder, "--yes"]);
    const written = await cli.run(["folders", "push", dir]);
    expect(written.code, written.stderr).toBe(0);
    // The witness: the backup brings back the file deleted while the server
    // was down, which is why the removal names it.
    expect(existsSync(join(dir, "Dropped.md"))).toBe(true);
    rmSync(join(dir, "Dropped.md"));
    const named = ["Packing list.md", "Plan.md", "New idea.md"];
    for (const name of named) {
      cpSync(join(aside, name), join(dir, name));
    }
    // Step 4: a file that differs but is not named was sent after the backup.
    const differs = readdirSync(aside)
      .filter((name) => name !== ".marfa" && !named.includes(name))
      .filter(
        (name) =>
          !existsSync(join(dir, name)) ||
          readFileSync(join(dir, name), "utf8") !==
            readFileSync(join(aside, name), "utf8"),
      );
    expect(differs).toEqual(["Late.md"]);
    const restoredLate = readFileSync(join(dir, "Late.md"), "utf8");
    expect(restoredLate).toContain("in the backup");
    cpSync(join(aside, "Late.md"), join(dir, "Late.md"));
    // Step 5. The witness: one push leaves the deletion waiting out the
    // folder's grace for a rename.
    const sent = await cli.run(["folders", "push", dir]);
    expect(sent.code, sent.stderr).toBe(0);
    const waiting = await cli.run(["folders", "status", dir]);
    expect(waiting.stdout).toContain("Dropped.md: waiting");
    await vi.waitFor(
      async () => {
        const pushed = await cli.run(["folders", "push", dir]);
        expect(pushed.code, pushed.stderr).toBe(0);
        const status = await cli.run(["folders", "status", dir]);
        expect(status.stdout).not.toContain("waiting");
      },
      { timeout: 30_000, interval: 1_000 },
    );

    const items = await cli.json<Listed>([
      "items",
      "list",
      "--type",
      "core.note",
      "--limit",
      "100",
    ]);
    const titles = items.data.map((item) => item.properties.title).sort();
    // A named file copied back over the file the new directory wrote is based on what the new instance holds, so its edit is sent; the late file names a version only the old instance reached, so it is kept as a conflicted copy beside its item.
    expect(titles).toEqual([
      "Late",
      "Late",
      "New idea",
      "Packing list",
      "Plan",
      "Unchanged",
    ]);
    const bodies = (title: string): string[] =>
      items.data
        .filter((item) => item.properties.title === title)
        .map((item) => String(item.properties.body))
        .sort();
    expect(bodies("Packing list")).toEqual([expect.stringContaining("boots")]);
    expect(bodies("Plan")).toEqual([expect.stringContaining("and second")]);
    expect(bodies("New idea")).toEqual([expect.stringContaining("brand new")]);
    expect(
      bodies("Late").some((body) => body.includes("sent after the backup")),
    ).toBe(true);
    expect(bodies("Late").some((body) => body.includes("in the backup"))).toBe(
      true,
    );
    expect(
      readdirSync(dir)
        .filter((name) => name !== ".marfa")
        .sort(),
    ).toEqual([
      "Late (2).md",
      "Late.md",
      "New idea.md",
      "Packing list.md",
      "Plan.md",
      "Unchanged.md",
    ]);
    // The ordinary placement order gives the path to one of the two, and the other is written beside it.
    expect(
      ["Late.md", "Late (2).md"]
        .map((name) => readFileSync(join(dir, name), "utf8"))
        .map((text) =>
          text.includes("sent after the backup") ? "copy" : "original",
        )
        .sort(),
    ).toEqual(["copy", "original"]);
    const status = await cli.run(["folders", "status", dir]);
    expect(status.stdout).toContain("6 file(s) in step");
  });
});
