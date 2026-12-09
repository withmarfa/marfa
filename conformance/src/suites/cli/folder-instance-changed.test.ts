import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, join } from "node:path";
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

const read = (dir: string, name: string): string =>
  readFileSync(join(dir, name), "utf8");

/** Copies every file of `from` but its `.marfa` folder into a new directory `to`. */
function copyBack(from: string, to: string): void {
  cpSync(from, to, {
    recursive: true,
    filter: (source) => basename(source) !== ".marfa",
  });
}

describe("a directory whose server is now another instance", () => {
  it("sends a directory's unsent changes to the instance a backup was restored into, with marfa commands alone and no item twice", async () => {
    const registry = join(root, "registry", "folders.json");
    const dir = join(root, "Home");
    const aside = join(root, "Home.before-restore");
    const second = join(root, "Second");
    const asideSecond = join(root, "Second.before-restore");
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
    writeFileSync(join(dir, "Recipe.md"), note("Recipe", "flour"));
    writeFileSync(join(dir, "Route.md"), note("Route", "north"));
    expect((await first.run(["folders", "push", dir])).code).toBe(0);
    // A second directory of the same folder on this Mac.
    await first.json(["folders", "add", second, "--folder", folder, "--yes"]);
    expect((await first.run(["folders", "push", second])).code).toBe(0);
    expect(readFileSync(join(second, "Plan.md"), "utf8")).toContain("first");
    const backup = await (await everythingClient(origin!)).exportArchive();
    expect(backup.status).toBe(200);
    const archive = join(root, "backup.tar");
    writeFileSync(archive, backup.data);
    // Sent after the backup was made, so the new instance lacks it, and no
    // queue holds it.
    writeFileSync(join(dir, "Late.md"), note("Late", "sent after the backup"));
    expect((await first.run(["folders", "push", dir])).code).toBe(0);
    expect((await first.run(["folders", "push", second])).code).toBe(0);
    expect(readFileSync(join(second, "Late.md"), "utf8")).toContain(
      "sent after the backup",
    );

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
    // Moved into a folder under its own name, so no text in it changes; a rename gives a note its new name as its title.
    mkdirSync(join(dir, "Trips"));
    renameSync(join(dir, "Route.md"), join(dir, "Trips", "Route.md"));
    renameSync(join(dir, "Recipe.md"), join(dir, "Recipe moved.md"));
    expect((await first.run(["folders", "push", dir])).code).toBe(3);
    // Edited after its move was read, so the folder holds both a move and an edit of it.
    const recipe = join(dir, "Recipe moved.md");
    writeFileSync(
      recipe,
      readFileSync(recipe, "utf8").replace("flour", "flour\nsugar"),
    );
    const unsent = await first.run(["folders", "push", dir]);
    expect(unsent.code, unsent.stderr).toBe(3);
    const unchanged = readFileSync(
      join(second, "Unchanged.md"),
      "utf8",
    ).replace("as it was", "as it was\nand more from the second directory");
    writeFileSync(join(second, "Unchanged.md"), unchanged);
    expect((await first.run(["folders", "push", second])).code).toBe(3);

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
    // Another writer edits the late note on the new instance, so its version 2 holds other text than the old instance's version 2, which the file names.
    const lateFile = readFileSync(join(dir, "Late.md"), "utf8");
    expect(lateFile).toContain("marfa_version: 2\n");
    const lateId = /^marfa_id: (.+)$/m.exec(lateFile)?.[1] ?? "";
    const theirs = await cli.json<ItemEnvelope>([
      "items",
      "update",
      lateId,
      "--version",
      "1",
      "--prop",
      "body=theirs on the new instance",
    ]);
    expect(theirs.item.version).toBe(2);

    const stopped = await cli.refused(["folders", "push", dir]);
    expect(JSON.stringify(stopped.envelope)).toContain("instance_changed");
    const stoppedSecond = await cli.refused(["folders", "push", second]);
    expect(JSON.stringify(stoppedSecond.envelope)).toContain(
      "instance_changed",
    );
    const files = (): Record<string, string> =>
      Object.fromEntries(
        readdirSync(dir, { recursive: true, encoding: "utf8" })
          .filter((name) => name.endsWith(".md") && !name.startsWith(".marfa"))
          .map((name) => [name, readFileSync(join(dir, name), "utf8")]),
      );
    const before = files();
    // The witness: the edits the server never received are in the files.
    expect(before["Packing list.md"]).toContain("boots");
    expect(before["Plan.md"]).toContain("and second");
    expect(before["New idea.md"]).toContain("brand new");
    expect(before["Recipe moved.md"]).toContain("sugar");

    const removed = await cli.run(["folders", "remove", dir]);
    expect(removed.code, removed.stderr).toBe(0);
    expect(removed.stdout).toMatch(/[1-9]\d* write\(s\) could not be sent/);
    const lines = removed.stdout.split("\n");
    for (const line of [
      "  deleted  Dropped.md",
      "  new      New idea.md",
      "  changed  Packing list.md",
      "  changed  Plan.md",
      "  moved    Recipe moved.md, from Recipe.md",
      "  changed  Recipe moved.md",
      "  moved    Trips/Route.md, from Route.md",
    ]) {
      expect(lines, removed.stdout).toContain(line);
    }
    expect(lines, "a file only moved was named as changed").not.toContain(
      "  changed  Trips/Route.md",
    );
    expect(removed.stdout).not.toContain("Unchanged.md");
    expect(removed.stdout).not.toContain("Late.md");
    expect(removed.stdout).toContain(
      `1. Move ${dir} aside, make an empty directory at ${dir}, and copy every file of the moved directory but its .marfa folder back into it, each at its own path.`,
    );
    expect(removed.stdout).toContain(
      "Nothing is overwritten: each file copied back is judged by its text, so a file that holds its item's text, or an earlier version of it, is bound to the item, and a file whose text the new instance never held becomes a conflicted copy to compare with its item: numbered beside the item where the file is at its item's path, and kept at its own path where the file was moved.",
    );
    expect(removed.stdout).toContain(
      "A file whose item is in the bin on the new instance comes back as a new item.",
    );
    expect(removed.stdout).toContain(
      "3. Delete each deleted file again. A file listed as both moved and changed stays at the path it moved to as a conflicted copy, and the folder wrote the item back at its old path: compare the two, delete the one you do not want, and move the other where you want it. Move each file listed only as moved from where the folder wrote it to the path it moved to. Never move a file onto another: where a file is already at the path, first move that one to a name no file has.",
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
    const removedSecond = await cli.run(["folders", "remove", second]);
    expect(removedSecond.code, removedSecond.stderr).toBe(0);
    expect(removedSecond.stdout.split("\n"), removedSecond.stdout).toContain(
      "  changed  Unchanged.md",
    );
    expect(removedSecond.stdout).not.toContain("Late.md");

    // Step 1: every file goes back before the folder is added, so each is judged by its text.
    renameSync(dir, aside);
    copyBack(aside, dir);
    // Step 2.
    await cli.json(["folders", "add", dir, "--folder", folder, "--yes"]);
    const written = await cli.run(["folders", "push", dir]);
    expect(written.code, written.stderr).toBe(0);
    // Step 3. The witness: the backup brings back the file deleted while the
    // server was down, which is why the removal names it.
    expect(existsSync(join(dir, "Dropped.md"))).toBe(true);
    const droppedId = /^marfa_id: (.+)$/m.exec(read(dir, "Dropped.md"))?.[1];
    rmSync(join(dir, "Dropped.md"));
    // The file only moved holds its item's text, so it is bound to the item and written back at the item's path, and the path it moved to is free.
    expect(read(dir, "Route.md")).toContain("north");
    expect(existsSync(join(dir, "Trips", "Route.md"))).toBe(false);
    mkdirSync(join(dir, "Trips"), { recursive: true });
    renameSync(join(dir, "Route.md"), join(dir, "Trips", "Route.md"));
    // The file moved and changed stays at the path it moved to as a conflicted copy, and the folder wrote the item back at its old path; the person keeps both, and nothing goes over either.
    expect(existsSync(join(dir, "Recipe (2).md"))).toBe(false);
    expect(read(dir, "Recipe moved.md")).toContain("sugar");
    expect(read(dir, "Recipe moved.md")).toContain("conflicted-copy");
    expect(read(dir, "Recipe.md")).toContain("flour");
    expect(read(dir, "Recipe.md")).not.toContain("sugar");
    // Step 4. The witness: one push leaves the deletion waiting out the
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
    const bodies = (listed: Listed, title: string): string[] =>
      listed.data
        .filter((item) => item.properties.title === title)
        .map((item) => String(item.properties.body))
        .sort();
    // Nothing is overwritten: the new instance keeps every text it held, the late note's text from another writer among them, and each file whose text it never held is kept as a conflicted copy of its item.
    expect(bodies(items, "Packing list")).toEqual([
      "socks\n",
      "socks\nboots\n",
    ]);
    expect(bodies(items, "Plan")).toEqual(["first\n", "first\nand second\n"]);
    expect(bodies(items, "Late")).toEqual([
      "sent after the backup\n",
      "theirs on the new instance",
    ]);
    expect(bodies(items, "New idea")).toEqual(["brand new\n"]);
    expect(bodies(items, "Unchanged")).toEqual(["as it was\n"]);
    // The rename gave the moved note the title of its new name.
    expect(bodies(items, "Recipe")).toEqual(["flour\n"]);
    expect(bodies(items, "Recipe moved")).toEqual(["flour\nsugar\n"]);
    expect(bodies(items, "Route")).toEqual(["north\n"]);
    expect(
      readdirSync(dir)
        .filter((name) => name !== ".marfa")
        .sort(),
    ).toEqual([
      "Late (2).md",
      "Late.md",
      "New idea.md",
      "Packing list (2).md",
      "Packing list.md",
      "Plan (2).md",
      "Plan.md",
      "Recipe moved.md",
      "Recipe.md",
      "Trips",
      "Unchanged.md",
    ]);
    expect(read(dir, "Recipe moved.md")).toContain("sugar");
    expect(read(dir, "Recipe.md")).not.toContain("sugar");
    expect(readdirSync(join(dir, "Trips"))).toEqual(["Route.md"]);
    expect(read(dir, "Trips/Route.md")).toContain("north");
    // The ordinary placement order gives the path to the original, and the copy is written beside it.
    expect(read(dir, "Late.md")).toContain("theirs on the new instance");
    expect(read(dir, "Late (2).md")).toContain("sent after the backup");
    expect(read(dir, "Packing list (2).md")).toContain("boots");
    expect(read(dir, "Plan (2).md")).toContain("and second");
    const status = await cli.run(["folders", "status", dir]);
    expect(status.stdout).toContain("11 file(s) in step");

    // The second directory follows the same steps once the first is done.
    renameSync(second, asideSecond);
    copyBack(asideSecond, second);
    await cli.json(["folders", "add", second, "--folder", folder, "--yes"]);
    for (let pass = 0; pass < 2; pass += 1) {
      const pushed = await cli.run(["folders", "push", second]);
      expect(pushed.code, pushed.stderr).toBe(0);
    }
    const after = await cli.json<Listed>([
      "items",
      "list",
      "--type",
      "core.note",
      "--limit",
      "100",
    ]);
    // The note the first directory deleted again is in the bin, so the second directory's file of it comes back as a new item, as the steps say.
    expect(bodies(items, "Dropped")).toEqual([]);
    expect(
      after.data
        .filter((item) => item.properties.title === "Dropped")
        .map((item) => [item.id === droppedId, item.properties.body]),
    ).toEqual([[false, "not wanted\n"]]);
    // The second directory's edit the new instance never held is a copy beside its item.
    expect(bodies(after, "Unchanged")).toEqual([
      "as it was\n",
      "as it was\nand more from the second directory\n",
    ]);
    // A file holding its item's text is bound to it, so nothing is sent for it and no copy is made.
    expect(bodies(after, "Packing list")).toEqual(
      bodies(items, "Packing list"),
    );
    expect(bodies(after, "Plan")).toEqual(bodies(items, "Plan"));
    expect(bodies(after, "Recipe")).toEqual(bodies(items, "Recipe"));
    expect(bodies(after, "Recipe moved")).toEqual(
      bodies(items, "Recipe moved"),
    );
    expect(bodies(after, "Route")).toEqual(bodies(items, "Route"));
    // The late text the first directory already kept as a copy is not copied again.
    expect(bodies(after, "Late")).toEqual(bodies(items, "Late"));
    expect(
      readdirSync(second)
        .filter((name) => name !== ".marfa")
        .map((name) => read(second, name))
        .filter((text) => text.includes("sent after the backup")).length,
      "the second directory lost the late text",
    ).toBeGreaterThan(0);
  });
});
