import {
  appendFileSync,
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { describe, it, expect, afterEach, vi } from "vitest";
import {
  answers,
  catchupTooOld,
  connected,
  edgeEvent,
  copyHeadRead,
  copyItemEvent,
  copyLiveReplay,
  copyStreamCursor,
  refusal,
  copyReplay,
  wireEdge,
  wireItem,
  wireType,
  typeCatalog,
  writeAnswers,
  SCRIPTED_INSTANCE,
} from "../../device/marfa-answers.js";
import {
  KEY,
  acceptUploads,
  folderHarness,
  folderItem,
  hashOf,
  requireBinary,
  scriptBlob,
  scriptFolderItem,
  scriptHydration,
} from "./harness.js";
import {
  CliFolder,
  refusalLine,
  type FolderSettings,
  type HeldCommand,
} from "../../device/cli-adapter.js";
import {
  BUILT_FOR,
  ScriptedServer,
  StreamFeed,
} from "../../device/scripted-server.js";
import { FolderDoor } from "../../device/folder-door.js";
import { pastSilentTurns, pastTheGrace } from "../../utils/core-waits.js";
import { writeSteadily } from "../../device/steady-writer.js";
import type { FolderHarness } from "./harness.js";
import type {
  Answer,
  RecordedRequest,
  Responder,
} from "../../device/scripted-server.js";
import type { WireItemOptions } from "../../device/marfa-answers.js";
import {
  EdgeDoor,
  checkedThenCaught,
  isContentWrite,
  bodyOf,
  frontOf,
  idIn,
  put,
  read,
  scriptFolderChanges,
  scriptFolderWrites,
  sentCreates,
  sentEdgeWrites,
  sentTitles,
  sentUpdates,
  settingsFile,
  withoutPlacements,
} from "./folders.shared.js";
import { withFault } from "../../utils/device-faults.js";
import { ON_MACOS } from "../../utils/platform.js";
import { tempFolder } from "../../utils/temp-folder.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

function placedPaths(edges: EdgeDoor): string[] {
  return [...edges.edges.values()]
    .filter((edge) => edge.edge_type === "in-folder")
    .map((edge) => String((edge.properties as Record<string, unknown>).path))
    .sort();
}

function postedEdges(harness: FolderHarness): number {
  return harness.server.requests.filter(
    (request) => request.method === "POST" && request.pathname === "/edges",
  ).length;
}

function copiesAsTheyArrive(door: () => FolderDoor | undefined) {
  return (request: RecordedRequest): Answer => {
    const copies = door()?.conflictedCopies() ?? [];
    const seen = BigInt(request.headers["last-event-id"] ?? "0");
    // The log's head moves only once there is something in it, and never back: a head behind the cursor the copy holds makes it build again.
    if (copies.length === 0) return copyReplay("2", []);
    return seen >= 3n
      ? copyReplay("3", [])
      : copyReplay(
          "3",
          copies.map(([id, row]) =>
            copyItemEvent(
              "3",
              "item.created",
              wireItem({ id, version: 1, properties: row.properties }),
              { tags: row.tags },
            ),
          ),
        );
  };
}

/** Sends two files one after the other, so a whole pass has run, and said what it says, after the one under test. */
async function laterPasses(made: FolderHarness): Promise<void> {
  for (const title of ["Later pass one", "Later pass two"]) {
    put(made, `${title}.md`, `---\ntitle: ${title}\n---\nbody\n`);
    await vi.waitFor(() => expect(sentTitles(made)).toContain(title), {
      timeout: 20_000,
      interval: 100,
    });
  }
}

describe("what a folder is", () => {
  it("reads its settings from the system.folder it is bound to", async () => {
    harness = await folderHarness("folder-settings", {
      settings: {
        query: { types: ["core.bookmark"] },
        defaults: {
          type: "core.bookmark",
          properties: { language: "en" },
          tags: ["inbox"],
        },
      },
      items: {
        "core.bookmark": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000001b1",
              type: "core.bookmark",
              properties: { title: "a bookmark", body: "held\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);

    const status = await harness.folder.device().status();
    expect(status.ok && status.value.pinned).toContain(harness.settings.id);

    put(harness, "new.md", "---\ntitle: A new file\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    const [sent] = sentCreates(harness);
    expect(
      sent?.type,
      "a new file did not become the type the folder's settings name",
    ).toBe("core.bookmark");
    expect((sent?.properties as Record<string, unknown>).language).toBe("en");
    expect(sent?.tier).toBe("library");
    expect(
      harness.server.requests
        .filter(
          (request) =>
            request.method === "POST" && request.pathname.endsWith("/tags"),
        )
        .flatMap(
          (request) => (JSON.parse(request.body) as { tags: string[] }).tags,
        ),
      "a new file went without the tag the folder's settings name",
    ).toEqual(["inbox"]);
    expect(
      existsSync(join(harness.dir, "a bookmark.md")),
      "the bookmark the query holds did not become a file",
    ).toBe(true);
  });

  it("takes settings changed on another device", async () => {
    const tagged = (id: string, title: string, tag: string) => ({
      item: { id, properties: { title, body: `${tag}\n` } },
      tags: [tag],
    });
    const before: FolderSettings = {
      query: { types: ["core.note"], filter: 'tags contains "a"' },
      defaults: { tags: ["a"] },
    };
    const after: FolderSettings = {
      query: { types: ["core.note"], filter: 'tags contains "b"' },
      defaults: { tags: ["b"] },
    };
    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-settings-changed", {
      settings: before,
      items: {
        "core.note": [
          tagged("01a00000-0000-7000-8000-0000000001a1", "tagged a", "a"),
          tagged("01a00000-0000-7000-8000-0000000001a2", "tagged b", "b"),
        ],
      },
      events: [
        ...checkedThenCaught((): Answer =>
          copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        ),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(existsSync(join(harness.dir, "tagged a.md"))).toBe(true);
    expect(existsSync(join(harness.dir, "tagged b.md"))).toBe(false);

    harness.settings.settings = after;
    harness.settings.version = 2;
    changed = folderItem(harness.settings);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      existsSync(join(harness.dir, "tagged b.md")),
      "the folder went on answering the query it was added with",
    ).toBe(true);
    expect(pushed.value.pull?.unmatched).toBe(1);
    expect(
      pushed.value.catch_up.hydrated?.query,
      "the changed settings did not hydrate the copy their query asks for",
    ).toEqual({ states: ["active", "archived"], filter: 'tags contains "b"' });

    put(harness, "new.md", "---\ntitle: New\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      queued.value
        .filter((row) => row.kind === "add_tag")
        .map((row) => row.tag),
      "a new file took the defaults the folder was added with",
    ).toEqual(["b"]);
  });

  it("hydrates again where its changed settings ask for another slice", async () => {
    const note = "01a00000-0000-7000-8000-0000000001c1";
    for (const { asks, settings, check } of [
      {
        asks: "other types",
        settings: { query: { types: ["core.bookmark"] } },
        check: () => {
          expect(existsSync(join(harness!.dir, "a bookmark.md"))).toBe(true);
          expect(
            existsSync(join(harness!.dir, "a note.md")),
            "the file of an item that left by type was taken away",
          ).toBe(true);
        },
      },
      {
        asks: "another tier",
        settings: { query: { types: ["core.note"], tier: "feed" as const } },
        check: () => undefined,
      },
    ]) {
      let changed: Record<string, unknown> = {};
      harness = await folderHarness("folder-settings-reslice", {
        items: {
          "core.note": [
            {
              item: {
                id: note,
                properties: { title: "a note", body: "held\n" },
              },
            },
          ],
          "core.bookmark": [
            {
              item: {
                id: "01a00000-0000-7000-8000-0000000001c2",
                type: "core.bookmark",
                properties: { title: "a bookmark", body: "held\n" },
              },
            },
          ],
        },
        edges: { "parent-of": [] },
        events: [
          ...checkedThenCaught((): Answer =>
            copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
          ),
          copyHeadRead("3"),
        ],
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(existsSync(join(harness.dir, "a bookmark.md"))).toBe(false);

      harness.settings.settings = settings;
      harness.settings.version = 2;
      changed = folderItem(harness.settings);
      const pushed = await harness.folder.push();
      expect(pushed.ok, `${asks}: ${JSON.stringify(pushed)}`).toBe(true);
      if (!pushed.ok) return;
      expect(
        pushed.value.catch_up.hydrated,
        `settings asking for ${asks} were answered from the copy as it was`,
      ).not.toBeNull();
      check();
      await harness.stop();
      harness = undefined;
    }
  });

  it("refuses to follow an item that is not a live folder", async () => {
    const id = "01a00000-0000-7000-8000-0000000001f2";
    for (const { what, row, refused } of [
      // The witness: the same add of a live folder is taken.
      {
        what: "a live folder",
        row: () =>
          folderItem({
            id,
            version: 1,
            settings: { query: { types: ["core.note"] } },
          }),
        refused: undefined,
      },
      {
        what: "an item of another type",
        row: () =>
          wireItem({ id, properties: { title: "a note", body: "x\n" } }),
        refused: "not a system.folder",
      },
      {
        what: "a revoked folder",
        row: () =>
          wireItem({
            id,
            type: "system.folder",
            state: "revoked",
            properties: {
              title: "gone",
              revoked_at: "2026-09-01T00:00:00.000Z",
            },
          }),
        refused: "is revoked",
      },
    ]) {
      const server = await ScriptedServer.start();
      scriptHydration(server, { head: "1" });
      server.copyAnswer(
        "GET",
        "/keys/current",
        answers.currentKey("fixture-key", { "*": "write" }),
      );
      server.copyAnswer("GET", `/items/${id}`, answers.updated(row()));
      const dir = join(tempFolder("marfa-folder-not-a-folder-"), "notes");
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.url,
        key: KEY,
      });
      try {
        const added = await folder.add(id);
        if (refused === undefined) {
          expect(
            added.ok,
            `${what} was refused: ${JSON.stringify(added)}`,
          ).toBe(true);
          continue;
        }
        expect(added.ok, `a directory was bound to ${what}`).toBe(false);
        if (added.ok) return;
        expect(added.refusal.raw, what).toContain(refused);
      } finally {
        await server.stop();
      }
    }
  });

  it("ends every command on a directory that is not a folder with the refused exit", () => {
    const base = tempFolder("marfa-not-followed-");
    const dir = join(base, "notes");
    mkdirSync(dir);
    const env = {
      ...process.env,
      MARFA_FOLDER_REGISTRY: join(base, "folders.json"),
    };
    for (const command of [
      ["push"],
      ["push", "--send-only"],
      ["pull"],
      ["status"],
      ["scan"],
      ["confirm"],
      ["restore"],
      ["hydrate"],
      ["unmatched"],
      ["remove"],
      ["watch", "--for-seconds", "1"],
    ]) {
      const [name, ...flags] = command;
      const ran = spawnSync(
        requireBinary(),
        [
          "folders",
          name!,
          dir,
          ...flags,
          "--url",
          "http://127.0.0.1:9",
          "--key",
          KEY,
        ],
        { env, encoding: "utf8" },
      );
      expect(
        [command.join(" "), ran.status, ran.stderr.includes("is not a folder")],
        `a directory that is not a folder was worked, or its refusal ended with another exit: ${ran.stderr}`,
      ).toEqual([command.join(" "), 1, true]);
    }
  });

  it("refuses to follow settings its key cannot read, naming the permission", async () => {
    const id = "01a00000-0000-7000-8000-0000000001f1";
    for (const [types, named] of [
      [{ "core.*": "write" }, true],
      [{ "*": "write" }, false],
    ] as const) {
      const server = await ScriptedServer.start();
      server.copyAnswer("GET", `/items/${id}`, answers.itemNotFound());
      server.copyAnswer(
        "GET",
        "/keys/current",
        answers.currentKey("fixture-key", { "*": "write" }, types),
      );
      const dir = join(tempFolder("marfa-folder-unreadable-"), "notes");
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.url,
        key: KEY,
      });
      try {
        const added = await folder.add(id);
        expect(
          added.ok,
          "a folder was added that cannot read its own settings",
        ).toBe(false);
        if (added.ok) return;
        expect(
          added.refusal.raw.includes("system.folder:read"),
          `the refusal to a key holding ${JSON.stringify(types)}: ${added.refusal.raw}`,
        ).toBe(named);
        // Written by every add that succeeds, so its absence is the refusal's doing.
        expect(existsSync(join(dir, ".marfa", "folder.yaml"))).toBe(false);
      } finally {
        await server.stop();
      }
    }
  });

  it("writes its settings out as one file in .marfa/", async () => {
    harness = await folderHarness("folder-settings-file", {
      settings: {
        query: { types: ["core.note"], filter: 'tags contains "kept"' },
        defaults: { tags: ["inbox"] },
        include: ["*.md"],
      },
    });
    expect(
      readdirSync(join(harness.dir, ".marfa")).filter(
        (name) => !name.startsWith("core."),
      ),
      "the settings went somewhere other than one file, or a record of its own stayed beside it",
    ).toEqual(["folder.yaml"]);
    const text = readFileSync(settingsFile(harness), "utf8");
    for (const line of [
      `folder: ${harness.settings.id}`,
      "version: 1",
      "- core.note",
      'filter: "tags contains \\"kept\\""',
      "- inbox",
      '- "*.md"',
    ]) {
      expect(text, `the settings file did not carry ${line}`).toContain(line);
    }
  });

  it("rewrites a settings file whose edit changes no setting", async () => {
    harness = await folderHarness("folder-settings-no-change", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    const sent = scriptFolderChanges(harness);
    const written = readFileSync(settingsFile(harness), "utf8");
    writeFileSync(settingsFile(harness), written + "# a comment of my own\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(sent, "an edit that changed no setting was sent").toEqual([]);
    expect(
      readFileSync(settingsFile(harness), "utf8"),
      "a file whose edit changed no setting stayed an edit, flagged or sent at every pass",
    ).toBe(written);
    expect(pushed.value.settings.written).toBe(true);

    // An edit that lands moves the file to version 2, the witness that an
    // edit is sent at all.
    writeFileSync(
      settingsFile(harness),
      written + "defaults:\n  tags:\n    - landed\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sent).toHaveLength(1);
    const current = readFileSync(settingsFile(harness), "utf8");
    expect(current).toContain("version: 2");

    writeFileSync(
      settingsFile(harness),
      current.replace("version: 2", "version: 1"),
    );
    const stale = await harness.folder.push();
    expect(stale.ok, JSON.stringify(stale)).toBe(true);
    if (!stale.ok) return;
    expect(
      sent,
      "a file naming only the settings in force was sent because its version line is older",
    ).toHaveLength(1);
    expect(readFileSync(settingsFile(harness), "utf8")).toBe(current);
    expect(stale.value.settings.written).toBe(true);

    writeFileSync(
      settingsFile(harness),
      current
        .replace("version: 2", "version: 1")
        .replace("title: folder", "title: renamed"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sent.at(-1)).toEqual({
      version: 1,
      title: "renamed",
      query: { types: ["core.note"] },
      defaults: { tags: ["landed"] },
    });

    const third = readFileSync(settingsFile(harness), "utf8");
    expect(third).toContain("version: 3");
    writeFileSync(
      settingsFile(harness),
      third.replace("version: 3", "version: 2").replace(/title: .*\n/, ""),
    );
    const left = await harness.folder.push();
    expect(left.ok, JSON.stringify(left)).toBe(true);
    if (!left.ok) return;
    expect(left.value.settings.flagged).toBeNull();
    expect(sent.at(-1)).toEqual({
      version: 2,
      query: { types: ["core.note"] },
      defaults: { tags: ["landed"] },
    });
    expect(readFileSync(settingsFile(harness), "utf8")).toContain(
      "title: renamed",
    );
  });

  it("sends a settings edit the folder door could not take for now at the next push", async () => {
    harness = await folderHarness("folder-settings-retried", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    const sent = scriptFolderChanges(
      harness,
      refusal(503, "service_unavailable", "try again"),
      { once: true },
    );
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") +
        "defaults:\n  tags:\n    - later\n",
    );
    const first = await harness.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    expect(first.value.settings.flagged).toContain("not sent yet");
    const second = await harness.folder.push();
    expect(second.ok, JSON.stringify(second)).toBe(true);
    if (!second.ok) return;
    expect(
      sent,
      "a server failure at the folder door was taken as a refusal, and the edit never sent again",
    ).toHaveLength(2);
    expect(second.value.settings).toMatchObject({ sent: true, flagged: null });
  });

  it("sends no settings edit while the server cannot say which instance it is", async () => {
    harness = await folderHarness("folder-settings-instance", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    const sent = scriptFolderChanges(harness);
    let restarting = true;
    harness.server.copyAnswer("GET", "/", () =>
      restarting
        ? refusal(503, "unavailable", "restarting")
        : answers.root(Number(BUILT_FOR)),
    );
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") +
        "defaults:\n  tags:\n    - later\n",
    );
    const first = await harness.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    expect(
      sent,
      "a settings edit went to a server whose instance the folder could not confirm",
    ).toHaveLength(0);
    expect(first.value.settings.flagged).toContain("which instance");

    // The witness: once the root answers, the same edit is sent.
    restarting = false;
    const second = await harness.folder.push();
    expect(second.ok, JSON.stringify(second)).toBe(true);
    expect(sent).toHaveLength(1);
  });

  it("sends an edit to its settings file through the folder door", async () => {
    harness = await folderHarness("folder-settings-edit", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    const sent = scriptFolderChanges(harness);
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") +
        "defaults:\n  tags:\n    - edited\n",
    );
    put(harness, "first.md", "---\ntitle: First\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sent,
      "the edit did not go to the folder door as the settings it changed, at the version the file was written from",
    ).toEqual([{ version: 1, defaults: { tags: ["edited"] } }]);
    expect(pushed.value.settings).toMatchObject({ sent: true, flagged: null });
    expect(readFileSync(settingsFile(harness), "utf8")).toContain("version: 2");
    const queued = await harness.folder.device().queue();
    expect(queued.ok && queued.value.map((row) => row.tag)).toContain("edited");

    const watching = harness.folder.watch();
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      await laterPasses(harness);
      // The watch goes on passing until a pass finds nothing, and every pass reads the settings file: only at rest does it have to hear the edit.
      await pastSilentTurns(3_000);
      writeFileSync(
        settingsFile(harness),
        readFileSync(settingsFile(harness), "utf8").replace(
          "- edited",
          "- edited again",
        ),
      );
      await vi.waitFor(() => expect(sent).toHaveLength(2), {
        timeout: 20_000,
        interval: 100,
      });
    } finally {
      await watching.stop();
    }
    expect(sent[1]).toEqual({
      version: 2,
      defaults: { tags: ["edited again"] },
    });
  });

  it("keeps its settings in force and flags the file when an edit is refused", async () => {
    const invalid = refusal(
      400,
      "validation_error",
      "that setting is not allowed",
    );
    for (const { refused, edit, why, answer = invalid } of [
      {
        refused: "by the folder door, for a conflict",
        edit: (text: string) => text.replace("- kept", "- conflicting"),
        why: "delete the file to take back the settings in force",
        answer: refusal(409, "version_conflict", "defaults changed since"),
      },
      {
        refused: "by the folder door",
        edit: (text: string) => text.replace("- kept", "- refused"),
        why: "the folder door refused it",
      },
      {
        refused: "because it names a query the folder cannot answer",
        edit: (text: string) =>
          text.replace(
            "query:\n",
            "query:\n  filter: backref[parent-of] exists\n",
          ),
        why: "backref",
      },
      {
        refused: "because it takes a setting out",
        edit: (text: string) => text.replace("title: folder\n", ""),
        why: "no longer names title",
      },
      {
        refused: "because it names a setting the folder does not know",
        edit: (text: string) => text + "ignores:\n  - drafts/\n",
        why: "unknown field `ignores`",
      },
      {
        refused: "because it does not parse",
        edit: (text: string) => text + "include: [not closed\n",
        why: "does not parse",
      },
      {
        refused: "because it names another folder",
        edit: (text: string) =>
          text.replace(
            /folder: \S+/,
            "folder: 01a00000-0000-7000-8000-0000000001f9",
          ),
        why: "names another folder",
      },
    ]) {
      harness = await folderHarness("folder-settings-refused", {
        settings: {
          query: { types: ["core.note"] },
          defaults: { tags: ["kept"] },
        },
      });
      scriptFolderWrites(harness);
      const sent = scriptFolderChanges(harness, answer);
      const edited = edit(readFileSync(settingsFile(harness), "utf8"));
      writeFileSync(settingsFile(harness), edited);
      put(harness, "new.md", "---\ntitle: New\n---\nbody\n");
      const pushed = await harness.folder.push();
      expect(pushed.ok, `${refused}: ${JSON.stringify(pushed)}`).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.settings.flagged, refused).toContain(why);
      expect(pushed.value.pull?.settings.flagged, refused).toContain(why);
      expect(
        readFileSync(settingsFile(harness), "utf8"),
        `the person's edit refused ${refused} was written over`,
      ).toBe(edited);
      const queued = await harness.folder.device().queue();
      expect(
        queued.ok &&
          queued.value
            .filter((row) => row.kind === "add_tag")
            .map((row) => row.tag),
        `an edit refused ${refused} was put in force anyway`,
      ).toEqual(["kept"]);
      const text = await harness.folder.pushText();
      expect(text.ok && text.value, refused).toContain("not in force");
      const pulled = await harness.folder.pullText();
      expect(pulled.ok && pulled.value, refused).toContain("not in force");
      expect(pulled.ok && pulled.value, refused).toContain(why);
      expect(sent.length, refused).toBe(
        refused.startsWith("by the folder door") ? 1 : 0,
      );
      if (refused === "by the folder door, for a conflict") {
        rmSync(settingsFile(harness));
        const reset = await harness.folder.push();
        expect(reset.ok && reset.value.pull?.settings.written).toBe(true);
        expect(readFileSync(settingsFile(harness), "utf8")).toContain("- kept");
      }
      await harness.stop();
      harness = undefined;
    }
  });

  it("rewrites its settings file when the settings change elsewhere", async () => {
    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-settings-rewritten", {
      events: [
        (): Answer =>
          copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    harness.settings.settings = {
      ...harness.settings.settings,
      defaults: { tags: ["from elsewhere"] },
    };
    harness.settings.version = 2;
    changed = folderItem(harness.settings);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.pull?.settings.written).toBe(true);
    const text = readFileSync(settingsFile(harness), "utf8");
    expect(
      text,
      "a change made elsewhere never reached the settings file",
    ).toContain("version: 2");
    expect(text).toContain("- from elsewhere");
  });

  it("does not write its settings file over the person's edit, and sends the edit", async () => {
    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-settings-edit-first", {
      events: [
        (): Answer =>
          copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    const edited =
      readFileSync(settingsFile(harness), "utf8") + "include:\n  - notes/**\n";
    writeFileSync(settingsFile(harness), edited);
    harness.settings.settings = {
      ...harness.settings.settings,
      defaults: { tags: ["from elsewhere"] },
    };
    harness.settings.version = 2;
    changed = folderItem(harness.settings);
    const caught = await harness.folder.device().catchUp();
    expect(caught.ok ? caught.value.applied : 0).toBe(1);
    const pulled = await harness.folder.pull();
    expect(pulled.ok && pulled.value.settings.written).toBe(false);
    expect(readFileSync(settingsFile(harness), "utf8")).toBe(edited);

    const sent = scriptFolderChanges(harness);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sent,
      "the edit went at a version other than the one its file was written from, so the door could not merge it",
    ).toEqual([{ version: 1, include: ["notes/**"] }]);
    const text = readFileSync(settingsFile(harness), "utf8");
    expect(text).toContain("- from elsewhere");
    expect(text).toContain("- notes/**");
  });

  it("bases an edit of its settings file on the version written in it", async () => {
    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-settings-stale-edit", {
      events: [
        (): Answer =>
          copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    const held = readFileSync(settingsFile(harness), "utf8");
    harness.settings.settings = {
      ...harness.settings.settings,
      defaults: { tags: ["from elsewhere"] },
    };
    harness.settings.version = 2;
    changed = folderItem(harness.settings);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(readFileSync(settingsFile(harness), "utf8")).toContain("version: 2");

    writeFileSync(
      settingsFile(harness),
      held.replace("title: folder", "title: renamed"),
    );
    const sent = scriptFolderChanges(harness);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sent[0]?.version,
      "an edit written from version 1 went as though it were made on the version the folder last wrote, so the door put its stale settings over another device's",
    ).toBe(1);
    expect(
      sent[0],
      "a stale file sent only what differs from the last write, which reads its old values as changes",
    ).toEqual({
      version: 1,
      title: "renamed",
      query: { types: ["core.note"] },
    });

    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8")
        .replace(/version: \d+/, "version: 0")
        .replace("title: renamed", "title: again"),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sent[1]).toEqual({ version: 3, title: "again" });

    for (const [line, title] of [
      ['version: "3"', "quoted"],
      ["version: 3.0", "decimal"],
    ] as const) {
      writeFileSync(
        settingsFile(harness),
        readFileSync(settingsFile(harness), "utf8")
          .replace(/version: \d+/, line)
          .replace(/title: \w+/, `title: ${title}`),
      );
      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        sent.at(-1)?.version,
        `a version line written ${line} was read as no line`,
      ).toBe(3);
      expect(sent.at(-1)?.title).toBe(title);
    }
  });

  it("makes a new document the query's first type that is not a file type", async () => {
    harness = await folderHarness("folder-type-fallback", {
      settings: { query: { types: ["core.file", "core.note"] } },
    });
    scriptFolderWrites(harness);
    put(harness, "new.md", "---\ntitle: New\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentCreates(harness).map((sent) => sent.type),
      "a new document became a file type, whose items are bytes",
    ).toEqual(["core.note"]);
  });

  it("refuses defaults its query would not hold", async () => {
    for (const { what, settings, named } of [
      {
        what: "a type",
        settings: {
          query: { types: ["core.note"] },
          defaults: { type: "core.bookmark" },
        },
        named: "core.bookmark",
      },
      {
        what: "a tier",
        settings: {
          query: { types: ["core.note"] },
          defaults: { tier: "feed" as const },
        },
        named: "feed",
      },
    ]) {
      const server = await ScriptedServer.start();
      scriptHydration(server, { head: "1" });
      server.copyAnswer(
        "GET",
        "/keys/current",
        answers.currentKey("fixture-key", { "*": "write" }),
      );
      const row = scriptFolderItem(server, settings);
      const dir = join(tempFolder("marfa-folder-defaults-refused-"), "notes");
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.url,
        key: KEY,
      });
      try {
        const added = await folder.add(row.id);
        expect(
          added.ok,
          `a folder took defaults naming ${what} its query does not hold, so every new file would fall outside it`,
        ).toBe(false);
        if (added.ok) return;
        expect(added.refusal.raw, what).toContain(named);
      } finally {
        await server.stop();
      }
    }

    harness = await folderHarness("folder-defaults-refused-file");
    scriptFolderWrites(harness);
    const sent = scriptFolderChanges(harness);
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") +
        "defaults:\n  type: core.bookmark\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok && pushed.value.settings.flagged).toContain(
      "core.bookmark",
    );
    expect(sent).toEqual([]);
    await harness.stop();
    harness = undefined;

    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-defaults-refused-later", {
      events: [
        (): Answer =>
          copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    harness.settings.settings = {
      query: { types: ["core.note"] },
      defaults: { type: "core.bookmark" },
    };
    harness.settings.version = 2;
    changed = folderItem(harness.settings);
    const later = await harness.folder.push();
    expect(
      later.ok,
      "a pass made new files of a type its own query does not hold",
    ).toBe(false);
    if (!later.ok) expect(later.refusal.raw).toContain("core.bookmark");
  });

  it("fills a new file's blanks from its defaults, never an edit's", async () => {
    const target = "01a00000-0000-7000-8000-0000000003a1";
    const parent = "01a00000-0000-7000-8000-0000000003a2";
    const existing = "01a00000-0000-7000-8000-0000000003a3";
    harness = await folderHarness("folder-defaults", {
      settings: {
        query: { types: ["core.note", "core.file"], tier: "feed" },
        defaults: {
          type: "core.note",
          tier: "feed",
          properties: {
            language: "en",
            status: "draft",
            body: "a default body",
            title: "Untitled",
          },
          tags: ["inbox"],
          edges: { references: [target], "parent-of": [parent] },
        },
      },
      items: {
        "core.note": [
          {
            item: {
              id: existing,
              tier: "feed",
              properties: { title: "existing", body: "as it was\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    expect((await harness.folder.pull()).ok).toBe(true);

    put(harness, "new.md", "---\ntitle: New\nstatus: mine\n---\nbody\n");
    put(
      harness,
      "own.md",
      '---\ntitle: Own\nchild-of: "[[existing]]"\n---\nbody\n',
    );
    put(harness, "plain.txt", "a text file\n");
    put(harness, "photo.png", "not really a picture");
    writeFileSync(
      join(harness.dir, "existing.md"),
      read(harness, "existing.md").replace("as it was", "edited here"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;

    const creates = sentCreates(harness);
    const note = creates.find(
      (sent) => (sent.properties as Record<string, unknown>).title === "New",
    );
    expect(
      note?.properties,
      "a default went over what the file's own frontmatter says, or left a blank unfilled",
    ).toMatchObject({ status: "mine", language: "en" });
    expect(
      (note?.properties as Record<string, unknown>).body,
      "a default for the body field went over the file's body",
    ).toBe("body\n");
    const plain = creates.find(
      (sent) =>
        (sent.properties as Record<string, unknown>).body === "a text file\n",
    );
    expect((plain?.properties as Record<string, unknown>).title).toBe(
      "Untitled",
    );
    expect(creates).toHaveLength(4);
    expect(
      creates.map((sent) => sent.tier),
      "a new file, a file item among them, went at a tier other than the defaults'",
    ).toEqual(["feed", "feed", "feed", "feed"]);
    const created = creates.map((sent) => String(sent.id));
    const own = String(
      creates.find(
        (sent) => (sent.properties as Record<string, unknown>).title === "Own",
      )?.id,
    );

    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      queued.value
        .filter((row) => row.kind === "add_tag")
        .map((row) => row.item_id)
        .sort(),
      "a new file went without the default tag, or an edit took it",
    ).toEqual([...created].sort());

    const edges = harness.server.requests
      .filter(
        (request) => request.method === "POST" && request.pathname === "/edges",
      )
      .map((request) => JSON.parse(request.body) as Record<string, unknown>)
      .filter((edge) => edge.edge_type !== "in-folder")
      .map(
        (edge) =>
          `${String(edge.from_id)} ${String(edge.edge_type)} ${String(edge.to_id)}`,
      )
      .sort();
    expect(
      edges,
      "a new file, a .txt or a file item among them, went without its default edges, or an edit took them",
    ).toEqual(
      created
        .flatMap((id) => [
          `${id} references ${target}`,
          `${id === own ? existing : parent} parent-of ${id}`,
        ])
        .sort(),
    );

    const [edit] = sentUpdates(harness).filter((sent) => sent.id === existing);
    expect(edit, "the edit was not sent").toBeDefined();
    expect(
      Object.keys((edit?.body.properties ?? {}) as Record<string, unknown>),
      "an edit took the defaults, which fill only what a new file leaves blank",
    ).not.toContain("language");
  });
  it("keeps each folder's state and queue to itself", async () => {
    harness = await folderHarness("folder-one", {
      settings: { query: { types: ["core.note"] } },
    });
    second = await folderHarness("folder-two", {
      settings: { query: { types: ["core.bookmark"] } },
      registry: harness.registry,
    });
    scriptFolderWrites(harness);
    scriptFolderWrites(second);

    put(harness, "first.md", "---\ntitle: First\n---\nin folder one\n");
    put(second, "second.md", "---\ntitle: Second\n---\nin folder two\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect((await second.folder.push()).ok).toBe(true);

    const queuedOne = await harness.folder.device().queue();
    const queuedTwo = await second.folder.device().queue();
    expect(queuedOne.ok && queuedTwo.ok).toBe(true);
    if (!queuedOne.ok || !queuedTwo.ok) return;
    const one = { value: withoutPlacements(harness, queuedOne.value) };
    const two = { value: withoutPlacements(second, queuedTwo.value) };
    expect(
      one.value.length,
      "one folder's queue holds the other's writes, so a push in one sends what was written in the other",
    ).toBe(1);
    expect(two.value.length).toBe(1);
    expect(
      one.value[0]?.id === two.value[0]?.id,
      "the two folders share a queue row, so they are one device with two faces rather than two devices",
    ).toBe(false);

    const [firstSent] = sentCreates(harness);
    const [secondSent] = sentCreates(second);
    expect(firstSent?.type).toBe("core.note");
    expect(
      secondSent?.type,
      "the second folder wrote the first folder's type, so a machine's folders share a slice rather than each being a view on its own",
    ).toBe("core.bookmark");
  });

  it("hydrates into an empty directory and pushes without holding anything else", async () => {
    harness = await folderHarness("folder-container", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000a",
              properties: { title: "From the server", body: "pulled\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);

    const pulled = await harness.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.written,
      "the folder hydrated into an empty directory and wrote nothing, so the container has the slice and no files",
    ).toBe(1);

    put(
      harness,
      "made-here.md",
      "---\ntitle: Made here\n---\nwritten in the container\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.drain.answered,
      "the folder queued the work and sent none of it, so discarding the container would lose it",
    ).toBeGreaterThan(0);

    rmSync(harness.dir, { recursive: true, force: true });
    expect(
      (await harness.folder.scan()).ok,
      "the folder still answers after its directory was discarded, so something about it lives outside the directory",
    ).toBe(false);
  });
});

describe("what a folder's query holds", () => {
  const note = (
    id: string,
    title: string,
    extra: Partial<WireItemOptions> = {},
  ): { item: WireItemOptions; tags?: string[] } => ({
    item: { id, properties: { title, body: `${title}\n` }, ...extra },
  });
  const target = "01a00000-0000-7000-8000-0000000002f1";
  const root = "01a00000-0000-7000-8000-0000000002f2";
  const parentOf = (id: string, source: string, child: string) => ({
    id,
    from_id: source,
    to_id: child,
    edge_type: "parent-of",
  });

  const files = (made: FolderHarness): string[] =>
    readdirSync(made.dir)
      .filter((name) => name.endsWith(".md"))
      .sort();

  const queries: Array<{
    condition: string;
    settings: FolderSettings;
    rows: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>;
    edges?: Record<string, Array<ReturnType<typeof parentOf>>>;
    held: string[];
  }> = [
    {
      condition: "type, with its subtree",
      settings: { query: { types: ["core.note"] } },
      rows: {
        "core.note": [
          note("01a00000-0000-7000-8000-000000000201", "a note"),
          note("01a00000-0000-7000-8000-000000000202", "a meeting", {
            type: "core.note.meeting",
          }),
          note("01a00000-0000-7000-8000-000000000203", "a bookmark", {
            type: "core.bookmark",
          }),
        ],
      },
      held: ["a meeting.md", "a note.md"],
    },
    {
      condition: "no type, which holds every type the key reads",
      settings: { query: {} },
      rows: {
        "core.note": [note("01a00000-0000-7000-8000-000000000211", "a note")],
        "core.bookmark": [
          note("01a00000-0000-7000-8000-000000000212", "a bookmark", {
            type: "core.bookmark",
          }),
        ],
      },
      held: ["a bookmark.md", "a note.md"],
    },
    {
      condition: "tier",
      settings: { query: { types: ["core.note"], tier: "feed" } },
      rows: {
        "core.note": [
          note("01a00000-0000-7000-8000-000000000221", "fed", {
            tier: "feed",
          }),
          note("01a00000-0000-7000-8000-000000000222", "kept"),
        ],
      },
      held: ["fed.md"],
    },
    {
      condition: "no tier, which holds the library tier",
      settings: { query: { types: ["core.note"] } },
      rows: {
        "core.note": [
          note("01a00000-0000-7000-8000-000000000223", "fed", {
            tier: "feed",
          }),
          note("01a00000-0000-7000-8000-000000000224", "kept"),
        ],
      },
      held: ["kept.md"],
    },
    {
      condition: "state",
      settings: { query: { types: ["core.note"], state: ["archived"] } },
      rows: {
        "core.note": [
          note("01a00000-0000-7000-8000-000000000231", "shelved", {
            state: "archived",
          }),
          note("01a00000-0000-7000-8000-000000000232", "live"),
        ],
      },
      held: ["shelved.md"],
    },
    {
      condition: "tags",
      settings: {
        query: { types: ["core.note"], filter: 'tags contains "keep"' },
      },
      rows: {
        "core.note": [
          {
            ...note("01a00000-0000-7000-8000-000000000241", "tagged"),
            tags: ["keep"],
          },
          note("01a00000-0000-7000-8000-000000000242", "untagged"),
        ],
      },
      held: ["tagged.md"],
    },
    {
      condition: "a property",
      settings: {
        query: {
          types: ["core.note"],
          filter: 'properties.status eq "ready"',
        },
      },
      rows: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-000000000251",
              properties: { title: "ready", body: "x\n", status: "ready" },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-000000000252",
              properties: { title: "draft", body: "x\n", status: "draft" },
            },
          },
        ],
      },
      held: ["ready.md"],
    },
    {
      condition: "an edge to an item",
      settings: {
        query: {
          types: ["core.note"],
          filter: `edge[references] eq "${target}"`,
        },
      },
      rows: {
        "core.note": [
          note("01a00000-0000-7000-8000-000000000261", "linked", {
            edges: {
              references: {
                data: [
                  wireEdge({
                    id: "01a00000-0000-7000-8000-0000000002e1",
                    from_id: "01a00000-0000-7000-8000-000000000261",
                    to_id: target,
                  }),
                ],
                next_cursor: null,
              },
            },
          }),
          note("01a00000-0000-7000-8000-000000000262", "unlinked"),
        ],
      },
      held: ["linked.md"],
    },
    {
      condition: "beneath an item",
      settings: { query: { types: ["core.note"], beneath: root } },
      rows: {
        "core.note": [
          note(root, "the root"),
          note("01a00000-0000-7000-8000-000000000271", "a child"),
          note("01a00000-0000-7000-8000-000000000272", "a grandchild"),
          note("01a00000-0000-7000-8000-000000000273", "a stranger"),
        ],
      },
      edges: {
        "parent-of": [
          parentOf(
            "01a00000-0000-7000-8000-0000000002e2",
            root,
            "01a00000-0000-7000-8000-000000000271",
          ),
          parentOf(
            "01a00000-0000-7000-8000-0000000002e3",
            "01a00000-0000-7000-8000-000000000271",
            "01a00000-0000-7000-8000-000000000272",
          ),
        ],
      },
      held: ["a child.md", "a grandchild.md", "the root.md"],
    },
  ];

  it("holds exactly what its query matches", async () => {
    for (const { condition, settings, rows, edges, held } of queries) {
      harness = await folderHarness("folder-query", {
        settings,
        items: rows,
        edges,
      });
      scriptFolderWrites(harness);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, `${condition}: ${JSON.stringify(pulled)}`).toBe(true);
      expect(files(harness), condition).toEqual(held);
      if (settings.query?.types === undefined) {
        const status = await harness.folder.device().status();
        expect(status.ok && status.value.slice_types).toEqual(["*"]);
        expect(
          harness.server.requests
            .filter(
              (sent) => sent.method === "GET" && sent.pathname === "/items",
            )
            .every((sent) => !sent.query.has("type")),
          "a query naming no type was hydrated by naming types",
        ).toBe(true);
      }
      await harness.stop();
      harness = undefined;
    }
  });

  it("holds archived items unless its query narrows state", async () => {
    const rows = {
      "core.note": [
        note("01a00000-0000-7000-8000-000000000281", "live"),
        note("01a00000-0000-7000-8000-000000000282", "shelved", {
          state: "archived",
        }),
      ],
    };
    harness = await folderHarness("folder-archived", { items: rows });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      files(harness),
      "a folder naming no state held only active items, as a list does",
    ).toEqual(["live.md", "shelved.md"]);

    second = await folderHarness("folder-active-only", {
      settings: { query: { types: ["core.note"], state: ["active"] } },
      items: rows,
    });
    scriptFolderWrites(second);
    expect((await second.folder.pull()).ok).toBe(true);
    expect(files(second)).toEqual(["live.md"]);
  });

  it("refuses a query condition it does not implement", async () => {
    for (const [filter, named] of [
      ["backref[parent-of] exists", "backref"],
      ["properties.due_at lte today", "relative to today"],
    ] as const) {
      let changed: Record<string, unknown> = {};
      harness = await folderHarness("folder-query-refused-later", {
        events: [
          (): Answer =>
            copyReplay("2", [copyItemEvent("2", "item.updated", changed)]),
          copyLiveReplay("2", []),
        ],
      });
      scriptFolderWrites(harness);
      harness.settings.settings = { query: { types: ["core.note"], filter } };
      harness.settings.version = 2;
      changed = folderItem(harness.settings);
      const later = await harness.folder.push();
      expect(
        later.ok,
        "a pass answered a query whose condition it cannot answer, as though the condition were not there",
      ).toBe(false);
      if (!later.ok) expect(later.refusal.raw).toContain(named);
      await harness.stop();
      harness = undefined;
    }

    for (const { condition, settings, named } of [
      {
        condition: "a backref, which a copy cannot answer whole",
        settings: { query: { filter: "backref[parent-of] exists" } },
        named: "backref",
      },
      {
        condition: "a relative date, which time alone would change",
        settings: { query: { filter: "properties.due_at lte today" } },
        named: "relative to today",
      },
      {
        condition: "a placement directory that climbs and comes back",
        settings: { first_placement: { "core.note": "Notes/../Tickets" } },
        named: "first_placement",
      },
      {
        condition: "a query member it does not know",
        settings: { query: { near: "01a00000-0000-7000-8000-0000000002f9" } },
        named: "near",
      },
      {
        condition: "a defaults member it does not know",
        settings: { defaults: { colour: "red" } },
        named: "colour",
      },
      {
        condition: "a removal threshold member it does not know",
        settings: { removal_threshold: { percent: 5 } },
        named: "percent",
      },
      {
        condition: "a full-pass interval under a minute",
        settings: { full_pass_interval_seconds: 59 },
        named: "full_pass_interval_seconds",
      },
      {
        condition: "a full-pass interval over a day",
        settings: { full_pass_interval_seconds: 86_401 },
        named: "full_pass_interval_seconds",
      },
      {
        condition: "a fraction of a second as the full-pass interval",
        settings: { full_pass_interval_seconds: 600.5 },
        named: "full_pass_interval_seconds",
      },
      {
        condition: "a negative full-pass interval",
        settings: { full_pass_interval_seconds: -60 },
        named: "full_pass_interval_seconds",
      },
      {
        condition: "a setting it does not know",
        settings: { ignores: ["drafts/"] },
        named: "ignores",
      },
      {
        condition: "no state at all",
        settings: { query: { state: [] } },
        named: "no state",
      },
      {
        condition: "a state a folder does not hold",
        settings: { query: { state: ["trashed"] } },
        named: "trashed",
      },
    ]) {
      const server = await ScriptedServer.start();
      const row = scriptFolderItem(server, settings as FolderSettings);
      const dir = join(tempFolder("marfa-folder-refused-"), "notes");
      const folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: server.url,
        key: KEY,
      });
      try {
        const added = await folder.add(row.id);
        expect(
          added.ok,
          `a folder took ${condition}, and would answer as though it were not there`,
        ).toBe(false);
        if (added.ok) return;
        expect(added.refusal.raw).toContain(named);
      } finally {
        await server.stop();
      }
    }
  });

  const joining = "01a00000-0000-7000-8000-0000000002a1";
  const joins: Array<{
    condition: string;
    settings: FolderSettings;
    item: { item: WireItemOptions; tags?: string[] };
    edges?: Record<string, Array<ReturnType<typeof parentOf>>>;
    change: () => ReturnType<typeof copyItemEvent>;
  }> = [
    {
      condition: "tag",
      settings: {
        query: { types: ["core.note"], filter: 'tags contains "keep"' },
      },
      item: note(joining, "joining"),
      change: () =>
        copyItemEvent(
          "2",
          "metadata.changed",
          wireItem(note(joining, "joining").item),
          {
            tags: ["keep"],
          },
        ),
    },
    {
      condition: "property",
      settings: {
        query: {
          types: ["core.note"],
          filter: 'properties.status eq "ready"',
        },
      },
      item: {
        item: {
          id: joining,
          properties: { title: "joining", body: "x\n", status: "draft" },
        },
      },
      change: () =>
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({
            id: joining,
            version: 2,
            properties: { title: "joining", body: "x\n", status: "ready" },
          }),
        ),
    },
    {
      condition: "state",
      settings: { query: { types: ["core.note"], state: ["active"] } },
      item: note(joining, "joining", { state: "archived" }),
      change: () =>
        copyItemEvent(
          "2",
          "item.state_changed",
          wireItem(note(joining, "joining").item),
        ),
    },
    {
      condition: "edge",
      settings: {
        query: {
          types: ["core.note"],
          filter: `edge[references] eq "${target}"`,
        },
      },
      item: note(joining, "joining"),
      change: () =>
        edgeEvent(
          "2",
          "edge.created",
          wireEdge({
            id: "01a00000-0000-7000-8000-0000000002e4",
            from_id: joining,
            to_id: target,
          }),
        ),
    },
    {
      condition: "beneath",
      settings: { query: { types: ["core.note"], beneath: root } },
      item: note(joining, "joining"),
      edges: { "parent-of": [] },
      change: () =>
        edgeEvent(
          "2",
          "edge.created",
          wireEdge(
            parentOf("01a00000-0000-7000-8000-0000000002e5", root, joining),
          ),
        ),
    },
  ];

  it("adds an item that starts to match", async () => {
    for (const { condition, settings, item, edges, change } of joins) {
      harness = await folderHarness("folder-joins", {
        settings,
        items: { "core.note": [note(root, "the root"), item] },
        edges,
        events: [
          ...checkedThenCaught(copyReplay("2", [change()])),
          copyLiveReplay("2", []),
        ],
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(existsSync(join(harness.dir, "joining.md")), condition).toBe(
        false,
      );
      const pushed = await harness.folder.push();
      expect(pushed.ok, `${condition}: ${JSON.stringify(pushed)}`).toBe(true);
      expect(
        existsSync(join(harness.dir, "joining.md")),
        `an item that came to match the query by ${condition} did not become a file at the next pass`,
      ).toBe(true);
      await harness.stop();
      harness = undefined;
    }
  });
});

describe("a query naming no type", () => {
  it("takes every type, and any default type, where its query names no type or the star", async () => {
    for (const query of [{}, { types: ["*"] }, { types: [" * "] }]) {
      const system = "01a00000-0000-7000-8000-0000000002c1";
      const note = "01a00000-0000-7000-8000-0000000002c2";
      harness = await folderHarness("folder-every-type", {
        settings: { query, defaults: { type: "core.bookmark" } },
        events: [
          ...checkedThenCaught(
            copyReplay("3", [
              copyItemEvent(
                "2",
                "item.created",
                wireItem({
                  id: system,
                  type: "system.connection",
                  properties: { title: "c" },
                }),
              ),
              copyItemEvent(
                "3",
                "item.created",
                wireItem({ id: note, properties: { title: "n", body: "b\n" } }),
              ),
            ]),
          ),
          copyLiveReplay("3", []),
        ],
      });
      scriptFolderWrites(harness);
      acceptUploads(harness.server);
      put(harness, "new.md", "---\ntitle: New\n---\nbody\n");
      put(harness, "photo.png", "not really a picture");
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      const types = sentCreates(harness)
        .map((sent) => String(sent.type))
        .sort();
      expect(
        types,
        `a file of some type was left out of a query naming ${JSON.stringify(query)}`,
      ).toHaveLength(2);
      expect(types[0]).toBe("core.bookmark");
      expect(types[1]).toMatch(/^core\.file/);
      expect((await harness.folder.device().get(note)).ok).toBe(true);
      expect(
        (await harness.folder.device().get(system)).ok,
        `a slice of every type took a system item: ${JSON.stringify(query)}`,
      ).toBe(false);
      await harness.stop();
      harness = undefined;
    }
  });
});

describe("files and items", () => {
  it("makes a file an item and an item a file", async () => {
    harness = await folderHarness("folder-both-ways", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000a",
              properties: { title: "from-server", body: "pulled\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);

    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      read(harness, "from-server.md"),
      "an item in the slice did not become a file, so half the folder is a one-way street",
    ).toContain("pulled");

    put(harness, "from-here.md", "---\ntitle: From here\n---\npushed\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok).toBe(true);
    if (!pushed.ok) return;
    const [sent] = sentCreates(harness);
    expect(
      (sent?.properties as Record<string, string>).body,
      "a file in the folder did not become an item, so nothing written on this machine reaches the server",
    ).toBe("pushed\n");
    expect(
      typeof sent?.id,
      "the create named no id, so the file has no item to name until the server answers",
    ).toBe("string");
  });

  it("carries frontmatter to properties and the body to the body", async () => {
    harness = await folderHarness("folder-frontmatter");
    scriptFolderWrites(harness);
    put(
      harness,
      "note.md",
      "---\ntitle: A note\ncount: 3\nundeclared_field: kept\nnested:\n  deep: true\nbody: a line of its own\n---\nThe body.\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    const [sent] = sentCreates(harness);
    const properties = sent?.properties as Record<string, unknown>;
    expect(properties.title).toBe("A note");
    expect(properties.count).toBe(3);
    expect(
      properties.undeclared_field,
      "a property the type does not declare was dropped on the way in, so a file's fields survive only if the type happened to name them",
    ).toBe("kept");
    expect(
      properties.nested,
      "a nested field was flattened or dropped, and a file's fields travel whole or not at all",
    ).toEqual({ deep: true });
    expect(
      properties.body,
      "the body did not arrive as the body, so the text of every note is somewhere other than where a reader looks for it",
    ).toBe("The body.\n");
  });

  it("writes a person's frontmatter back in the order they wrote it", async () => {
    harness = await folderHarness("folder-frontmatter-order");
    scriptFolderWrites(harness);
    put(
      harness,
      "note.md",
      "---\nzebra: last in the alphabet\napple: first\nmango: in between\ntitle: Ordered\n---\nbody\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    // A field the type declares is ordered by the type: a real server answers `body` and `title` first, so asserting where `title` lands would assert something only the scripted server does.
    const own = ["zebra", "apple", "mango"];
    const written = read(harness, "note.md");
    expect(
      written,
      "the folder never wrote the file back, so what is being read is what this fixture itself typed and the order below is its own",
    ).toMatch(/^marfa_id:/m);
    const fields = [...written.matchAll(/^([a-z_]+):/gm)]
      .map((found) => found[1])
      .filter((field) => own.includes(field));
    expect(
      fields.length,
      "none of the file's own fields came back at all, so the assertion below is about an empty list",
    ).toBe(own.length);
    expect(
      fields,
      "the folder rewrote the person's frontmatter in an order nobody asked for, which is a change to their file on the first pull and one no scan can tell from a change they made",
    ).toEqual(own);
  });

  it("preserves frontmatter bytes through metadata, remote edits and presentation-only saves", async () => {
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-frontmatter-preserved", {
      events: [edges.stream()],
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      edges,
      door: (made) => {
        door = made;
      },
      tagging: (request) => {
        const id = request.pathname.split("/")[2]!;
        const row = door!.rows.get(id)!;
        const tags = [
          ...new Set([
            ...(row.tags ?? []),
            ...(JSON.parse(request.body) as { tags: string[] }).tags,
          ]),
        ];
        edges.events.push(
          copyItemEvent(
            String(edges.events.length + 2),
            "metadata.changed",
            wireItem({ id, version: row.version, properties: row.properties }),
            { tags },
          ),
        );
        return undefined;
      },
    });
    const prefix =
      "---\r\n# café\r\nzebra: 1.10 # number\r\ninteger: 1.00\r\ntitle: 'Styled'\r\nlist: [a, 'b']\r\nnested: {keep: 'é', change: old}\r\ntags: beta, alpha\r\nstate: null\r\nblock: |\r\n  text\r\n";
    put(harness, "styled.md", `${prefix}---\r\nBody\r\n`);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const id = idIn(harness, "styled.md");
    expect(id).toBeTruthy();
    const first = read(harness, "styled.md");
    expect(first).toContain("marfa_version: 1\r\n");
    expect(first.slice(0, prefix.length)).toBe(prefix);
    expect(first.endsWith("---\r\nBody\r\n")).toBe(true);
    const saves = sentUpdates(harness).length;
    const scan = await harness.folder.scan();
    expect(scan.ok && scan.value.updated).toBe(0);
    expect(sentUpdates(harness)).toHaveLength(saves);

    edges.logItem(
      "item.updated",
      door!.update(id!, {
        properties: { nested: { keep: "é", change: "new" } },
        version: 1,
      }),
    );
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const pulled = await harness.folder.pull();
    expect(pulled.ok && pulled.value.rewritten).toBe(1);
    const second = first
      .replace("change: old", "change: new")
      .replace("marfa_version: 1", "marfa_version: 2");
    expect(read(harness, "styled.md")).toBe(second);

    const reformatted = second
      .replace("zebra: 1.10 # number", "zebra: 1.100 # my spelling")
      .replace("tags: beta, alpha", "tags: ['alpha', beta]")
      .replace("state: null", "state: active")
      .replace("marfa_version: 2", 'marfa_version: "2"');
    put(harness, "styled.md", reformatted);
    const again = await harness.folder.push();
    expect(again.ok && again.value.scan.updated).toBe(0);
    expect(again.ok && again.value.pull?.rewritten).toBe(0);
    expect(read(harness, "styled.md")).toBe(reformatted);
    expect(sentUpdates(harness)).toHaveLength(saves);

    edges.logItem(
      "item.updated",
      door!.update(id!, { properties: {}, version: 2 }),
    );
    const stepped = await harness.folder.push();
    expect(stepped.ok && stepped.value.catch_up.caught_up?.applied).toBe(1);
    expect(read(harness, "styled.md")).toBe(reformatted);
  });

  it("treats a fence pair holding a list or one line as a body", async () => {
    harness = await folderHarness("folder-fence-list");
    scriptFolderWrites(harness);
    const texts = [
      "---\n- just\n- a list\n---\nbody\n",
      "---\nA heading\n---\nbody\n",
    ];
    put(harness, "list.md", texts[0]!);
    put(harness, "line.md", texts[1]!);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentCreates(harness)
        .map((sent) => (sent.properties as Record<string, unknown>).body)
        .sort(),
      "a list or a line between rules was read as frontmatter, or held",
    ).toEqual([...texts].sort());
  });

  it("treats a body opening with a horizontal rule as a body", async () => {
    harness = await folderHarness("folder-rule");
    scriptFolderWrites(harness);
    // Two horizontal rules, which look exactly like a fence pair: read as frontmatter, the first paragraph is gone.
    const text = "---\n\nA paragraph after a rule.\n\n---\n\nAnother.\n";
    put(harness, "rule.md", text);
    expect((await harness.folder.push()).ok).toBe(true);

    const [sent] = sentCreates(harness);
    const properties = sent?.properties as Record<string, unknown>;
    expect(
      properties.body,
      "a body opening with a horizontal rule was read as frontmatter, so its first paragraph is gone and the loss has been written to the server",
    ).toBe(text);
    expect(
      Object.keys(properties).filter(
        (key) => key !== "body" && key !== "title",
      ),
      "the rule yielded properties, which means part of the body became fields",
    ).toEqual([]);

    expect((await harness.folder.pull()).ok).toBe(true);
    const again = await harness.folder.scan();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(
      again.value.updated,
      "the file changed under the folder's own hand, so every pass pushes a change nobody made",
    ).toBe(0);
  });

  it("reads past a byte-order mark and writes the file back without it", async () => {
    harness = await folderHarness("folder-byte-order-mark");
    scriptFolderWrites(harness);
    const text = "---\ntitle: Marked\ncolor: blue\n---\nThe body.\n";
    put(harness, "marked.md", `\uFEFF${text}`);
    expect(
      readFileSync(join(harness.dir, "marked.md")).subarray(0, 3),
      "the file was not written with the mark, so what follows proves nothing about one",
    ).toEqual(Buffer.from([0xef, 0xbb, 0xbf]));
    expect((await harness.folder.push()).ok).toBe(true);

    const [sent] = sentCreates(harness);
    const properties = sent?.properties as Record<string, unknown>;
    expect(
      [properties.title, properties.color, properties.body],
      "a byte-order mark hid the frontmatter, so the fields became body text and the title and properties are gone",
    ).toEqual(["Marked", "blue", "The body.\n"]);

    const written = readFileSync(join(harness.dir, "marked.md"));
    expect(
      written.toString("utf8"),
      "the folder never wrote the file back, so the absence of the mark below would be the fixture's own",
    ).toMatch(/^marfa_id:/m);
    expect(
      written.subarray(0, 3).toString("utf8"),
      "the folder wrote the mark back, or wrote its fields after it where only it can see them",
    ).toBe("---");

    const again = await harness.folder.scan();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(
      again.value.updated,
      "the file changed under the folder's own hand, so every pass pushes a change nobody made",
    ).toBe(0);
  });

  it("takes the edge with a link the body no longer names", async () => {
    harness = await folderHarness("folder-link-removed");
    scriptFolderWrites(harness);
    put(harness, "target.md", "---\ntitle: Target\n---\nthe other end\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    put(
      harness,
      "source.md",
      "---\ntitle: Source\n---\nsee [[target]] for more\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee nothing for more\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);

    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      withoutPlacements(harness, queued.value).filter(
        (row) => row.kind === "delete_edge",
      ).length,
      "the edge outlived the link, so the next pull writes the line back and the person deletes it again forever",
    ).toBe(1);

    expect((await harness.folder.push()).ok).toBe(true);
    const after = read(harness, "source.md");
    expect(
      after,
      "the pull left the file as the person saved it, so the absence below is their own typing rather than anything the folder decided",
    ).toMatch(/^marfa_id:/m);
    expect(
      after,
      "the folder put the link back into the file after the person took it out, which is a fight the person cannot win",
    ).not.toContain("[[target]]");
  });

  it("keeps an edge the file never carried, whoever made it", async () => {
    harness = await folderHarness("folder-edge-from-elsewhere");
    scriptFolderWrites(harness);
    put(harness, "target.md", "---\ntitle: Target\n---\nthe other end\n");
    put(harness, "source.md", "---\ntitle: Source\n---\nno link at all\n");
    expect((await harness.folder.push()).ok).toBe(true);

    const device = harness.folder.device();
    const rows = await device.queue();
    expect(rows.ok).toBe(true);
    if (!rows.ok) return;
    const ids = rows.value
      .filter((row) => row.kind === "create_item")
      .map((row) => row.item_id as string);
    expect(
      ids.length,
      "the two files never became items, so there is nothing for an edge to join",
    ).toBe(2);

    const made = await device.createEdge({
      source: ids[0]!,
      target: ids[1]!,
      type: "references",
    });
    expect(made.ok, `the edge was refused: ${JSON.stringify(made)}`).toBe(true);

    // The person types one word into the file. A scan runs before any pull.
    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nno link at all, and a word more\n",
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.updated,
      "the edit was not seen at all, so nothing below could have deleted anything",
    ).toBe(1);

    const queued = await device.queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      withoutPlacements(harness, queued.value).filter(
        (row) => row.kind === "delete_edge",
      ),
      "one keystroke in a file destroyed an edge made somewhere else, because an edge nothing has rendered yet looks exactly like a link the person removed",
    ).toEqual([]);
  });

  it("removes no edge at all when a link in the body names nothing", async () => {
    harness = await folderHarness("folder-unresolved-link");
    scriptFolderWrites(harness);
    put(
      harness,
      "target.md",
      "---\ntitle: Different target\n---\nthe other end\n",
    );
    put(harness, "other.md", "---\ntitle: Other\n---\nanother end\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    put(
      harness,
      "source.md",
      "---\ntitle: Source\n---\nsee [[target]] for more, and [[other]]\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    const device = harness.folder.device();
    const before = await device.queue();
    expect(before.ok).toBe(true);
    if (!before.ok) return;
    const made = withoutPlacements(harness, before.value).filter(
      (row) => row.kind === "create_edge",
    );
    expect(
      made.length,
      "the links never became edges, so there is nothing here for a later scan to remove",
    ).toBe(2);

    renameSync(join(harness.dir, "target.md"), join(harness.dir, "moved.md"));
    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee [[targt]] for more, and a word\n",
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      [scanned.value.renamed, scanned.value.updated],
      "the rename and the edit were not both seen, so nothing below is about the window they share",
    ).toEqual([1, 1]);

    const queued = await device.queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      withoutPlacements(harness, queued.value).filter(
        (row) => row.kind === "delete_edge",
      ),
      "the folder destroyed an edge while a link stopped resolving, so renaming a file while editing another quietly cuts a connection, the one whose link is gone as well as the one whose link still says otherwise",
    ).toEqual([]);

    // The witness: once every link resolves, the removal of `other`'s edge
    // lands, and only that one.
    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee [[moved]] for more, and a word\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);
    const after = await device.queue();
    expect(after.ok).toBe(true);
    if (!after.ok) return;
    const other = sentCreates(harness).find(
      (sent) => (sent.properties as Record<string, unknown>).title === "Other",
    );
    const toOther = made.find((row) => row.to_id === other?.id);
    expect(toOther).toBeDefined();
    expect(
      withoutPlacements(harness, after.value)
        .filter((row) => row.kind === "delete_edge")
        .map((row) => row.edge_id),
    ).toEqual([toOther?.edge_id]);
  });

  it("remembers a link it stood down over, so a later removal still lands", async () => {
    harness = await folderHarness("folder-stand-down-memory");
    scriptFolderWrites(harness);
    put(harness, "one.md", "---\ntitle: One\n---\nfirst\n");
    put(harness, "two.md", "---\ntitle: Different second\n---\nsecond\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    put(
      harness,
      "source.md",
      "---\ntitle: Source\n---\nsee [[one]] and [[two]]\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    const device = harness.folder.device();
    const first = await device.queue();
    expect(first.ok).toBe(true);
    if (!first.ok) return;
    expect(
      withoutPlacements(harness, first.value).filter(
        (row) => row.kind === "create_edge",
      ).length,
      "the two links never became edges, so there is nothing for a later removal to land on",
    ).toBe(2);

    renameSync(join(harness.dir, "two.md"), join(harness.dir, "moved.md"));
    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee [[one]] and [[two]], plus a word\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);

    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee [[one]] only\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);

    const queued = await device.queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    expect(
      withoutPlacements(harness, queued.value).filter(
        (row) => row.kind === "delete_edge",
      ).length,
      "the stand-down dropped the link out of the folder's memory for good, so removing it later does nothing and the next pull writes it back forever",
    ).toBe(1);
  });

  it("keeps an edge of a kind it could not have made", async () => {
    harness = await folderHarness("folder-foreign-edge");
    scriptFolderWrites(harness);
    put(harness, "target.md", "---\ntitle: Target\n---\nthe other end\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    put(
      harness,
      "source.md",
      "---\ntitle: Source\n---\nsee [[target]] for more\n",
    );
    expect((await harness.folder.push()).ok).toBe(true);

    const device = harness.folder.device();
    const rows = await device.queue();
    expect(rows.ok).toBe(true);
    if (!rows.ok) return;
    const edge = withoutPlacements(harness, rows.value).find(
      (row) => row.kind === "create_edge",
    );
    expect(
      edge,
      "the link never became an edge, so there is nothing here of any kind to keep",
    ).toBeDefined();

    const made = await device.createEdge({
      source: edge!.item_id as string,
      target: edge!.to_id as string,
      type: "mentions",
    });
    expect(made.ok, `the edge was refused: ${JSON.stringify(made)}`).toBe(true);

    writeFileSync(
      join(harness.dir, "source.md"),
      "---\ntitle: Source\n---\nsee nothing for more\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);

    const queued = await device.queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const deleted = withoutPlacements(harness, queued.value).filter(
      (row) => row.kind === "delete_edge",
    );
    expect(
      deleted.length,
      "the link the person removed took no edge with it, so this fixture is not looking at a removal at all",
    ).toBeGreaterThan(0);
    expect(
      deleted.map((row) => row.edge_id),
      "the folder removed an edge of a kind it could not have made and cannot make again, on the strength of a line it never wrote",
    ).toEqual([edge!.edge_id]);
  });

  it("takes another device's change at the next push, without a hydration", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c1";
    harness = await folderHarness("folder-push-catches-up", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "elsewhere", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: {
                title: "elsewhere",
                body: "changed on another device",
              },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    // The witness: the file holds what the hydration brought.
    expect(read(harness, "elsewhere.md")).toContain("as it was");

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      read(harness, "elsewhere.md"),
      "a push wrote the folder out from a copy that never heard of the change another device made",
    ).toContain("changed on another device");
    // Taken from the log: the witness that a push can hydrate is `› hydrates again at a push whose cursor the log has aged past`.
    expect(pushed.value.catch_up.caught_up?.applied).toBe(1);
    expect(
      [pushed.value.hydrated, pushed.value.catch_up.hydrated ?? null],
      "the push hydrated to take a change the log held",
    ).toEqual([null, null]);
  });

  it("takes another device's change at a pull alone, without a hydration", async () => {
    const id = "01a00000-0000-7000-8000-0000000000d1";
    harness = await folderHarness("folder-pull-catches-up", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "pulled", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: {
                title: "pulled",
                body: "changed on another device",
              },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    const asked = (): number =>
      harness!.server.requests.filter(
        (request) => request.pathname === "/events",
      ).length;
    const before = asked();
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(asked(), "a pull told not to catch up read the event log").toBe(
      before,
    );
    // The witness: the copy as it stands holds the change from nowhere yet.
    expect(read(harness, "pulled.md")).toContain("as it was");

    const pulled = await harness.folder.pullCatchingUp();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(asked()).toBeGreaterThan(before);
    expect(
      read(harness, "pulled.md"),
      "a pull wrote the folder out from a copy that never heard of the change another device made",
    ).toContain("changed on another device");
    expect(pulled.value.catch_up?.caught_up?.applied).toBe(1);
    expect(pulled.value.catch_up?.hydrated ?? null).toBeNull();
    expect(
      harness.server.requests.filter(
        (request) => request.method !== "GET" && request.method !== "POST",
      ),
      "a pull sent a write",
    ).toEqual([]);
  });

  it("keeps the words a person saved and a scan queued, when a pull catches up with another client's change to the same note", async () => {
    const id = "01a00000-0000-7000-8000-0000000000d3";
    harness = await folderHarness("folder-pull-keeps-scanned", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "scanned", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: {
                title: "scanned",
                body: "changed on another client",
              },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const mine = read(harness, "scanned.md").replace(
      "as it was",
      "words I saved here",
    );
    expect(mine).toContain("words I saved here");
    put(harness, "scanned.md", mine);
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    const queued = await harness.folder.device().queue();
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    // The witness: the scan queued the edit and sent nothing.
    expect(queued.ok && queued.value.map((write) => write.kind)).toContain(
      "update_item",
    );

    const pulled = await harness.folder.pullCatchingUp();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    // The witness: the other client's change reached the copy.
    expect(pulled.value.catch_up?.caught_up?.applied).toBe(1);
    expect(pulled.value.unwritten).toBe(0);
    expect(
      read(harness, "scanned.md"),
      "a pull wrote another client's text over a file whose edit was queued and not yet sent",
    ).toContain("words I saved here");
    expect(read(harness, "scanned.md")).not.toContain(
      "changed on another client",
    );
    const after = await harness.folder.device().queue();
    expect(after.ok && after.value.map((write) => write.kind)).toContain(
      "update_item",
    );
  });

  it("writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes", async () => {
    const ids = [
      "01a00000-0000-7000-8000-0000000000e1",
      "01a00000-0000-7000-8000-0000000000e2",
    ];
    const changed = wireItem({
      id: ids[0]!,
      version: 2,
      properties: { title: "part 0", body: "changed elsewhere" },
    });
    // The first stream carries one event and no `stream_live`, so it stays open until the connection is cut.
    let cut = false;
    harness = await folderHarness("folder-pull-part-way", {
      items: {
        "core.note": ids.map((id, index) => ({
          item: {
            id,
            version: 1,
            properties: { title: `part ${String(index)}`, body: "as it was" },
          },
        })),
      },
      events: [
        (): Answer =>
          cut
            ? copyLiveReplay("2", [copyItemEvent("2", "item.updated", changed)])
            : {
                kind: "sse",
                hold: true,
                frames: [
                  connected,
                  copyStreamCursor("2"),
                  copyItemEvent("2", "item.updated", changed),
                ],
              },
      ],
    });
    scriptFolderWrites(harness);
    const running = harness.folder.pullCatchingUp();
    await vi.waitFor(() =>
      expect(
        harness!.server.requests.some(
          (request) => request.pathname === "/events",
        ),
      ).toBe(true),
    );
    // Nothing says when the device has taken the event; only time shows it has, and the witness below fails where it had not.
    await pastSilentTurns(1_000);
    await harness.server.offline();
    const broken = await running;
    cut = true;
    await harness.server.online();
    expect(broken.ok, "a pull whose catch-up broke off ended 0").toBe(false);
    if (broken.ok) return;
    expect(broken.refusal.raw).toContain('"exit":3');
    expect(broken.refusal.raw).toContain("Peer disconnected");
    expect(existsSync(join(harness.dir, "part 0.md"))).toBe(false);
    expect(existsSync(join(harness.dir, "part 1.md"))).toBe(false);

    // The witness that the copy took the event: it now refuses to write at all.
    const held = await harness.folder.pull();
    expect(held.ok).toBe(false);
    if (held.ok) return;
    expect(held.refusal.raw).toContain("restore_checks_pending");
    expect(held.refusal.raw).toContain("marfa folders pull");
    expect(existsSync(join(harness.dir, "part 0.md"))).toBe(false);

    const later = await harness.folder.pullCatchingUp();
    expect(later.ok, JSON.stringify(later)).toBe(true);
    if (!later.ok) return;
    expect(later.value.exit).toBe(0);
    expect(read(harness, "part 0.md")).toContain("changed elsewhere");
    expect(read(harness, "part 1.md")).toContain("as it was");
  });

  it("says why a push's catch-up broke off after taking an event, not that its pull was refused", async () => {
    const id = "01a00000-0000-7000-8000-0000000000e3";
    const changed = wireItem({
      id,
      version: 2,
      properties: { title: "part", body: "changed elsewhere" },
    });
    harness = await folderHarness("folder-push-part-way", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "part", body: "as it was" },
            },
          },
        ],
      },
      events: [
        {
          kind: "sse",
          hold: true,
          frames: [
            connected,
            copyStreamCursor("2"),
            copyItemEvent("2", "item.updated", changed),
          ],
        },
      ],
    });
    scriptFolderWrites(harness);
    const running = harness.folder.push();
    await vi.waitFor(() =>
      expect(
        harness!.server.requests.some(
          (request) => request.pathname === "/events",
        ),
      ).toBe(true),
    );
    // Nothing says when the device has taken the event; only time shows it has, and the witness below fails where it had not.
    await pastSilentTurns(1_000);
    await harness.server.offline();
    const broken = await running;
    await harness.server.online();

    expect(broken.ok, JSON.stringify(broken)).toBe(true);
    if (!broken.ok) return;
    expect(broken.value.exit).toBe(3);
    expect(JSON.stringify(broken.value.catch_up)).toContain(
      "Peer disconnected",
    );
    expect(broken.value.pull).toBeNull();
    expect(existsSync(join(harness.dir, "part.md"))).toBe(false);
    // The witness that the copy took the event, which alone refuses the pull.
    const held = await harness.folder.pull();
    expect(held.ok ? "" : held.refusal.raw).toContain("restore_checks_pending");
  });

  it("pulls the copy as the last catch-up left it from a server it cannot reach, and says the catch-up failed", async () => {
    const id = "01a00000-0000-7000-8000-0000000000d2";
    harness = await folderHarness("folder-pull-offline", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "unreached", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "unreached", body: "changed elsewhere" },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    expect(existsSync(join(harness.dir, "unreached.md"))).toBe(false);

    await harness.server.offline();
    const offline = await harness.folder.pullCatchingUp();
    await harness.server.online();
    expect(
      offline.ok,
      `a pull that could not reach the server failed rather than writing out what it holds: ${JSON.stringify(offline)}`,
    ).toBe(true);
    if (!offline.ok) return;
    expect(offline.value.catch_up?.failed).toMatch(
      /^request to http:\/\/127\.0\.0\.1:\d+ failed: /,
    );
    expect(
      offline.value.exit,
      "a pull that could not catch up ended 0, so nothing told a script to try again",
    ).toBe(3);
    expect(offline.value.written).toBe(1);
    expect(read(harness, "unreached.md")).toContain("as it was");

    // The witness: the same pull online catches up.
    const online = await harness.folder.pullCatchingUp();
    expect(online.ok, JSON.stringify(online)).toBe(true);
    expect(read(harness, "unreached.md")).toContain("changed elsewhere");
  });

  it("takes another device's change while watching, without a hydration", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c2";
    harness = await folderHarness("folder-watch-follows", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "watched", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "watched", body: "changed while watching" },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    const watching = harness.folder.watch();
    try {
      await vi.waitFor(
        () =>
          expect(read(harness!, "watched.md")).toContain(
            "changed while watching",
          ),
        { timeout: 20_000, interval: 100 },
      );
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      await watching.stop();
    }
  });

  it("keeps syncing both ways while a file changes twice a second", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c4";
    harness = await folderHarness("folder-watch-steady", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "remote", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "remote", body: "changed elsewhere" },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    const log = put(harness, "log.md", "a log\n");
    let lines = 0;
    // Faster than the watch's debounce, and for the whole run, so nothing below can be waiting for it to stop.
    const writing = setInterval(() => {
      lines += 1;
      appendFileSync(log, `line ${lines}\n`);
    }, 500);
    const watching = harness.folder.watch();
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      await laterPasses(harness);
      put(
        harness,
        "other.md",
        "---\ntitle: Other\n---\nwritten beside the log\n",
      );
      await vi.waitFor(
        () => {
          expect(
            read(harness!, "remote.md"),
            "a change from the server never reached the folder while one file kept changing",
          ).toContain("changed elsewhere");
          expect(
            sentTitles(harness!),
            "a new file never reached the server while another file kept changing",
          ).toContain("Other");
        },
        { timeout: 30_000, interval: 100 },
      );
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      clearInterval(writing);
      await watching.stop();
    }
  });

  it("sends a file being copied in only once it stops changing, while every other file goes on", async () => {
    harness = await folderHarness("folder-watch-copying", {
      settings: { query: { types: ["core.note", "core.file"] } },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    const uploads = () =>
      harness!.server.requests
        .filter(
          (request) =>
            request.method === "POST" && request.pathname === "/blobs",
        )
        .map((request) => request.raw);
    const copying = join(harness.dir, "movie.bin");
    writeFileSync(copying, Buffer.alloc(0));
    // Faster than the watch's debounce, for longer than it waits for the folder to settle, so passes run while the copy is under way.
    const writing = writeSteadily(copying, 50);
    await writing.started;
    const watching = harness.folder.watch();
    let whole: Buffer;
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      await laterPasses(harness);
      put(harness, "other.md", "---\ntitle: Other\n---\nwritten beside it\n");
      // The witness: a pass ran, and sent a file, while the copy went on.
      await vi.waitFor(
        () => {
          expect(
            sentTitles(harness!),
            "no pass ran while the copy went on, so nothing below shows a pass passing it over",
          ).toContain("Other");
        },
        { timeout: 30_000, interval: 100 },
      );
      // Longer than a watch waits for a changing folder to settle, so it passes over the copy.
      await pastSilentTurns(6_000);
      await writing.stop();
      whole = readFileSync(copying);
      // A stall of the writer longer than the settle window lets the watch send the file part-way, so the whole file is the upload to wait for.
      await vi.waitFor(
        () => {
          expect(sentTitles(harness!)).toContain("movie.bin");
          expect(uploads().at(-1)?.length).toBe(whole.length);
        },
        { timeout: 30_000, interval: 100 },
      );
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      try {
        await writing.stop();
      } finally {
        await watching.stop();
      }
    }
    const sizes = uploads().map((bytes) => bytes.length);
    expect(
      writing.neverSettled() ? sizes : sizes.slice(-1),
      `a file still being copied in was uploaded half-written (the writer's longest pause was ${String(writing.longestPause())} ms)`,
    ).toEqual([whole.length]);
    expect(uploads().at(-1)).toEqual(whole);
  });

  it("says once that a file which never stops changing has not been sent", async () => {
    harness = await folderHarness("folder-watch-never-settles", {
      settings: { query: { types: ["core.note", "core.file"] } },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    const log = join(harness.dir, "capture.bin");
    writeFileSync(log, Buffer.alloc(0));
    const writing = writeSteadily(log, 10);
    await writing.started;
    const said = "capture.bin: still changing, so not sent yet";
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () => {
          expect(watching.stdout).toContain(said);
        },
        { timeout: 30_000, interval: 100 },
      );
      // Each note below is sent by a pass that began after the one that spoke; `watch-settle-ceiling` starts the next pass while the file keeps changing, so the watch has passed twice more with the file unsettled.
      for (const title of ["after-first", "after-second"]) {
        writeFileSync(join(harness.dir, `${title}.md`), `# ${title}\n`);
        await vi.waitFor(
          () => {
            expect(sentTitles(harness!)).toContain(title);
          },
          { timeout: 30_000, interval: 100 },
        );
      }
      const saidTimes = watching.stdout.split(said).length - 1;
      const sentWhileChanging = harness.server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/blobs",
      );
      await writing.stop();
      expect(
        writing.neverSettled() ? saidTimes : 1,
        `a watch said the same still-changing file at every pass: ${watching.stdout}`,
      ).toBe(1);
      expect(
        writing.neverSettled() ? sentWhileChanging : [],
        `a file that never stopped changing was uploaded part-written (its writer's longest pause was ${String(writing.longestPause())} ms)`,
      ).toEqual([]);
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      try {
        await writing.stop();
      } finally {
        await watching.stop();
      }
    }
  });

  describe("a copy whose reach changes under a push", () => {
    async function rekeyed(
      label: string,
      {
        catalog = () => typeCatalog(),
        again = false,
        refused,
      }: { catalog?: () => Answer; again?: boolean; refused?: string } = {},
    ): Promise<{ harness: FolderHarness; changed: () => boolean }> {
      const notes: Array<{ item: WireItemOptions }> = [];
      const stream = new StreamFeed();
      const made = await folderHarness(label, {
        items: { "core.note": notes },
        stream,
      });
      let changed = false;
      const refusedIds = new Set<string>();
      const held = scriptFolderWrites(made, {
        creating: (answer, request) => {
          const { id, properties } = JSON.parse(request.body) as {
            id: string;
            properties: { title?: unknown };
          };
          if (refused !== undefined && properties.title === refused) {
            held.delete(id);
            refusedIds.add(id);
            return refusal(
              400,
              "validation_error",
              "That title is not allowed",
            );
          }
          if (answer.kind === "json" && answer.status === 201) {
            const { item } = answer.body as { item: WireItemOptions };
            notes.push({ item });
          }
          return answer;
        },
        reading: (answer, request) => {
          if (changed && !again) return answer;
          if (!made.server.requests.includes(request)) return answer;
          if (refusedIds.has(request.pathname.split("/").at(-1) ?? "")) {
            return answer;
          }
          changed = true;
          // The server ends an open copy stream whose reach changed with this frame.
          stream.push({
            event: "reach_changed",
            data: { event_type: "reach_changed" },
          });
          stream.end();
          return refusal(409, "reach_changed", "The reach has changed");
        },
      });
      made.server.copyAnswer("GET", "/types", () =>
        changed ? catalog() : typeCatalog(),
      );
      return { harness: made, changed: () => changed };
    }

    function hydrations(made: FolderHarness): number {
      return made.server.requests.filter(
        (request) =>
          request.method === "GET" &&
          request.pathname === "/events" &&
          request.headers["last-event-id"] === undefined &&
          request.headers["x-marfa-reach"] === undefined,
      ).length;
    }

    it.each([
      { run: "push", sendOnly: false },
      { run: "send-only push", sendOnly: true },
    ])(
      "builds the copy again and delivers every waiting write in the same $run",
      async ({ sendOnly }) => {
        const made = await rekeyed(
          `folder-push-reach-changed${sendOnly ? "-send-only" : ""}`,
        );
        harness = made.harness;
        for (const title of ["One", "Two"]) {
          put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
        }
        const before = hydrations(harness);
        const pushed = sendOnly
          ? await harness.folder.pushSendOnly()
          : await harness.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        if (!pushed.ok) return;
        // The witness: the server did say the reach changed, under this push.
        expect(made.changed()).toBe(true);
        expect(
          hydrations(harness) - before,
          "the push did not build the copy again",
        ).toBe(1);
        expect(pushed.value.exit, JSON.stringify(pushed.value)).toBe(0);
        expect(pushed.value.drain.undelivered).toBe(0);
        expect(pushed.value.rebuilt?.items).toBeGreaterThan(0);
        expect(
          sentTitles(harness).sort(),
          "a write was lost, or sent twice, across the rebuild",
        ).toEqual(["One", "Two"]);

        const again = await harness.folder.push();
        expect(again.ok, JSON.stringify(again)).toBe(true);
        if (!again.ok) return;
        expect(again.value.exit).toBe(0);
        expect(again.value.rebuilt).toBeNull();
        expect(sentTitles(harness).sort()).toEqual(["One", "Two"]);
      },
    );

    it("reports a refusal from before the reach changed with the writes sent after the rebuild", async () => {
      const made = await rekeyed("folder-push-reach-changed-after-refusal", {
        refused: "Alpha",
      });
      harness = made.harness;
      for (const title of ["Alpha", "Beta", "Gamma"]) {
        put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
      }
      const before = hydrations(harness);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      // The witness: the reach changed under this push, after the refusal.
      expect(made.changed()).toBe(true);
      expect(hydrations(harness) - before).toBe(1);
      const refusals = pushed.value.drain.verdicts.filter(
        (verdict) =>
          verdict.kind === "create_item" && verdict.verdict === "refused",
      );
      expect(
        refusals.map((verdict) => verdict.refusal?.code),
        `the refusal from before the rebuild left the push's report: ${JSON.stringify(pushed.value.drain)}`,
      ).toEqual(["validation_error"]);
      expect(pushed.value.exit, JSON.stringify(pushed.value)).toBe(0);
      expect(pushed.value.drain.undelivered).toBe(0);
      expect(
        sentTitles(harness).sort(),
        "a write was lost, or sent twice, across the rebuild",
      ).toEqual(["Alpha", "Beta", "Gamma"]);
      const queued = await harness.folder.device().queue();
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      if (!queued.ok) return;
      expect(
        queued.value
          .filter(
            (write) =>
              write.kind === "create_item" && write.verdict === "refused",
          )
          .map((write) => write.reason),
      ).toEqual(["validation_error"]);
    });

    it("builds the copy again where the drain after the pull meets the changed reach, and finishes the push", async () => {
      const edges = new EdgeDoor();
      harness = await folderHarness("folder-push-reach-changed-after-pull", {
        items: {
          "core.note": [
            {
              item: {
                id: "01a00000-0000-7000-8000-0000000099a1",
                properties: { title: "One", body: "made elsewhere\n" },
              },
            },
            {
              item: {
                id: "01a00000-0000-7000-8000-0000000099a2",
                properties: { title: "Two", body: "made elsewhere\n" },
              },
            },
          ],
        },
      });
      let changed = false;
      edges.reading = () => {
        if (changed) return undefined;
        changed = true;
        return refusal(409, "reach_changed", "The reach has changed");
      };
      scriptFolderWrites(harness, { edges });
      const before = hydrations(harness);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(changed).toBe(true);
      expect(pushed.value.pull?.written).toBe(2);
      expect(
        hydrations(harness) - before,
        "the push did not build the copy again after the pull",
      ).toBe(1);
      expect(pushed.value.rebuilt).not.toBeNull();
      expect(pushed.value.exit, JSON.stringify(pushed.value)).toBe(0);
      expect(pushed.value.drain.undelivered).toBe(0);
      expect(placedPaths(edges)).toEqual(["One.md", "Two.md"]);
      expect(
        harness.server.requests.filter(
          (request) =>
            request.method === "POST" && request.pathname === "/edges",
        ),
        "a placement was sent twice across the rebuild",
      ).toHaveLength(2);

      const again = await harness.folder.push();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      if (!again.ok) return;
      expect(again.value.exit).toBe(0);
      expect(again.value.rebuilt).toBeNull();
      expect([again.value.drain.answered, again.value.pull?.written]).toEqual([
        0, 0,
      ]);
    });

    it("builds the copy again while watching and delivers every waiting write, still watching", async () => {
      const made = await rekeyed("folder-watch-reach-changed");
      harness = made.harness;
      for (const title of ["One", "Two"]) {
        put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
      }
      const before = hydrations(harness);
      const watching = harness.folder.watch();
      try {
        await vi.waitFor(
          () =>
            expect(sentTitles(harness!).sort(), watching.stderr).toEqual([
              "One",
              "Two",
            ]),
          { timeout: 30_000, interval: 100 },
        );
        expect(made.changed()).toBe(true);
        expect(hydrations(harness) - before).toBeGreaterThanOrEqual(1);
        expect(watching.running(), watching.stderr).toBe(true);
      } finally {
        await watching.stop();
      }
      expect(sentTitles(harness).sort()).toEqual(["One", "Two"]);
    });

    it("builds the copy again only once in a push, and ends it copy_expired where the reach changes again", async () => {
      const made = await rekeyed("folder-push-reach-changes-twice", {
        again: true,
      });
      harness = made.harness;
      for (const title of ["One", "Two", "Three"]) {
        put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
      }
      const before = hydrations(harness);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
      if (pushed.ok) return;
      expect(pushed.refusal.code).toBe("copy_expired");
      expect(pushed.refusal.raw).toContain("reach_changed");
      expect(hydrations(harness) - before).toBe(1);
      // The witness: the drain after the rebuild went, and read the answered
      // write back under the new reach, which was refused again.
      const settingsId = harness.settings.id;
      expect(
        harness.server.requests.filter(
          (request) =>
            request.method === "GET" &&
            /^\/items\/[^/]+$/.test(request.pathname) &&
            request.pathname !== `/items/${settingsId}` &&
            request.headers["x-marfa-reach"] !== undefined,
        ),
      ).toHaveLength(2);
      expect(sentTitles(harness)).toEqual(["One"]);
    });

    it("ends the push with the rebuild's own failure, keeping the writes for the next push", async () => {
      let failing = true;
      const made = await rekeyed("folder-push-reach-changed-rebuild-fails", {
        catalog: () => (failing ? answers.serverFault() : typeCatalog()),
      });
      harness = made.harness;
      for (const title of ["One", "Two"]) {
        put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
      }
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
      if (pushed.ok) return;
      expect(made.changed()).toBe(true);
      // The witness for the code: the drain alone ends `copy_expired`.
      expect(
        pushed.refusal.code,
        "the push said the copy expired rather than why the rebuild failed",
      ).toBe("server");
      expect(pushed.refusal.raw).toContain('"exit":3');
      expect(sentTitles(harness)).toHaveLength(1);
      const queued = await harness.folder.device().queue();
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
      if (!queued.ok) return;
      expect(
        queued.value.filter(
          (write) => write.kind === "create_item" && write.verdict === null,
        ),
        "the write waiting behind the change was not kept",
      ).toHaveLength(1);

      failing = false;
      const next = await harness.folder.push();
      expect(next.ok, JSON.stringify(next)).toBe(true);
      if (!next.ok) return;
      expect(next.value.exit).toBe(0);
      expect(
        sentTitles(harness).sort(),
        "a write was lost, or sent twice, after the rebuild failed",
      ).toEqual(["One", "Two"]);
    });

    it("reports a placement refused where its own read meets the changed reach, and does not send it again", async () => {
      const edges = new EdgeDoor();
      edges.placing = (edge) =>
        edge.edge_type === "in-folder"
          ? refusal(
              403,
              "edge_type_not_permitted",
              "Write access to edge type denied",
            )
          : undefined;
      let changed = false;
      edges.reading = () => {
        if (changed) return undefined;
        changed = true;
        return refusal(409, "reach_changed", "The reach has changed");
      };
      harness = await folderHarness("folder-push-reach-changed-refused-read", {
        items: {
          "core.note": [
            {
              item: {
                id: "01a00000-0000-7000-8000-0000000099b1",
                properties: { title: "Elsewhere", body: "made elsewhere\n" },
              },
            },
          ],
        },
      });
      scriptFolderWrites(harness, { edges });
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      // The witness: the refusal's own read was refused under the new reach.
      expect(changed).toBe(true);
      expect(pushed.value.rebuilt).not.toBeNull();
      expect(
        pushed.value.drain.verdicts.map((entry) => [
          entry.kind,
          entry.verdict,
          entry.refusal?.code,
        ]),
        "the refusal whose read met the changed reach left the push's report",
      ).toEqual([["create_edge", "refused", "edge_type_not_permitted"]]);
      expect(placedPaths(edges)).toEqual([]);

      const next = await harness.folder.push();
      expect(next.ok, JSON.stringify(next)).toBe(true);
      if (!next.ok) return;
      expect(postedEdges(harness), "a refused placement was sent again").toBe(
        1,
      );
    });

    it("pulls again after a rebuild at the drain after the pull, writing what the new reach holds and keeping a file it no longer reads", async () => {
      const edges = new EdgeDoor();
      const one = "01a00000-0000-7000-8000-0000000099c1";
      const two = "01a00000-0000-7000-8000-0000000099c2";
      const three = "01a00000-0000-7000-8000-0000000099c3";
      const notes: Array<{ item: WireItemOptions }> = [
        { item: { id: one, properties: { title: "One", body: "one\n" } } },
        { item: { id: two, properties: { title: "Two", body: "two\n" } } },
      ];
      harness = await folderHarness("folder-push-reach-changed-pull-again", {
        items: { "core.note": notes },
      });
      const rows = scriptFolderWrites(harness, { edges });
      let changed = false;
      edges.reading = () => {
        if (changed) return undefined;
        changed = true;
        const properties = { title: "Three", body: "three\n" };
        notes.splice(1, 1, { item: { id: three, properties } });
        const held = rows.get(two);
        rows.delete(two);
        if (held !== undefined) rows.set(three, { ...held, properties });
        return refusal(409, "reach_changed", "The reach has changed");
      };
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(changed).toBe(true);
      expect(pushed.value.rebuilt).not.toBeNull();
      expect(pushed.value.exit, JSON.stringify(pushed.value)).toBe(0);
      expect(
        existsSync(join(harness.dir, "Three.md")),
        "the push did not pull what the rebuilt copy holds",
      ).toBe(true);
      expect(placedPaths(edges)).toContain("Three.md");
      expect(readFileSync(join(harness.dir, "Two.md"), "utf8")).toContain(
        "two\n",
      );

      const next = await harness.folder.push();
      expect(next.ok, JSON.stringify(next)).toBe(true);
      if (!next.ok) return;
      expect(next.value.scan.lost).toBe(1);
      expect(sentTitles(harness)).toEqual([]);
      expect(readFileSync(join(harness.dir, "Two.md"), "utf8")).toContain(
        "two\n",
      );
    });
  });

  describe("a copy that falls behind the log", () => {
    const id = "01a00000-0000-7000-8000-0000000000c3";
    const agedOut: Answer = {
      kind: "sse",
      frames: [connected, copyStreamCursor("900"), catchupTooOld("500", "1")],
    };

    async function behind(
      label: string,
      events: Responder[],
    ): Promise<FolderHarness> {
      const made = await folderHarness(label, {
        items: {
          "core.note": [
            {
              item: {
                id,
                version: 1,
                properties: { title: "aged", body: "as it was" },
              },
            },
          ],
        },
        events,
      });
      scriptFolderWrites(made);
      expect((await made.folder.pull()).ok).toBe(true);
      expect(read(made, "aged.md")).toContain("as it was");
      made.items["core.note"]![0]!.item = {
        id,
        version: 2,
        properties: { title: "aged", body: "changed elsewhere" },
      };
      return made;
    }

    it("hydrates again at a push whose cursor the log has aged past", async () => {
      harness = await behind("folder-push-aged-out", [
        ...checkedThenCaught(agedOut),
        copyHeadRead("900"),
      ]);
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.catch_up.hydrated?.items).toBe(2);
      expect(
        read(harness, "aged.md"),
        "a push whose cursor aged out wrote the folder from the copy it could no longer keep current",
      ).toContain("changed elsewhere");
    });

    it("hydrates again while watching when the log ages past its cursor", async () => {
      harness = await behind("folder-watch-aged-out", [
        agedOut,
        copyHeadRead("900"),
        copyLiveReplay("900", []),
      ]);
      const watching = harness.folder.watch();
      try {
        await vi.waitFor(
          () =>
            expect(read(harness!, "aged.md"), watching.stderr).toContain(
              "changed elsewhere",
            ),
          { timeout: 20_000, interval: 100 },
        );
        expect(watching.running(), watching.stderr).toBe(true);
      } finally {
        await watching.stop();
      }
    });

    it("keeps watching through a hydration that failed, and tries it again", async () => {
      harness = await behind("folder-watch-hydration-fails", [
        agedOut,
        answers.serverFault(),
        answers.serverFault(),
        copyHeadRead("900"),
        copyLiveReplay("900", []),
      ]);
      const watching = harness.folder.watch();
      try {
        await vi.waitFor(
          () =>
            expect(read(harness!, "aged.md"), watching.stderr).toContain(
              "changed elsewhere",
            ),
          { timeout: 20_000, interval: 100 },
        );
        expect(watching.running(), watching.stderr).toBe(true);
        // The witness: the first hydration did fail.
        expect(watching.stderr).toContain(
          "could not read the folder's items from the server",
        );
      } finally {
        await watching.stop();
      }
      expect(
        watching.stderr.split(
          "could not read the folder's items from the server",
        ).length - 1,
        `a watch said it could not hydrate at every attempt rather than once: ${watching.stderr}`,
      ).toBe(1);
    });

    it("waits out a rate limit's Retry-After before hydrating again while watching", async () => {
      const asked: number[] = [];
      const timed =
        (answer: Answer): Responder =>
        () => {
          asked.push(Date.now());
          return answer;
        };
      harness = await behind("folder-watch-hydration-limited", [
        agedOut,
        timed(answers.rateLimited()),
        timed(copyHeadRead("900")),
        copyLiveReplay("900", []),
      ]);
      const watching = harness.folder.watch();
      try {
        await vi.waitFor(
          () =>
            expect(read(harness!, "aged.md"), watching.stderr).toContain(
              "changed elsewhere",
            ),
          { timeout: 20_000, interval: 100 },
        );
      } finally {
        await watching.stop();
      }
      // The first wait is a second; the rate limit names two.
      expect(asked).toHaveLength(2);
      expect(
        asked[1]! - asked[0]!,
        "the watch hydrated again before the wait the rate limit named",
      ).toBeGreaterThanOrEqual(1900);
    });

    it("ends the watch and says so when its hydration meets an answer no retry changes", async () => {
      harness = await behind("folder-watch-hydration-refused", [
        agedOut,
        answers.forbidden("forbidden"),
      ]);
      const watching = harness.folder.watch();
      try {
        // The witness is `› keeps watching through a hydration that failed,
        // and tries it again`: a 500 in the same place keeps it running.
        await vi.waitFor(
          () =>
            expect(
              watching.running(),
              `a watch went on after its hydration was refused, so nothing says the folder no longer keeps up: ${watching.stderr}`,
            ).toBe(false),
          { timeout: 20_000, interval: 100 },
        );
        expect(watching.stderr).toContain(
          "the server's changes stopped reaching this directory",
        );
        expect(watching.stderr).toContain("forbidden");
      } finally {
        await watching.stop();
      }
    });

    it("hydrates at the next push after one whose hydration failed", async () => {
      harness = await behind("folder-push-hydration-fails", [
        ...checkedThenCaught(agedOut),
        answers.serverFault(),
        copyHeadRead("900"),
        copyLiveReplay("900", []),
      ]);
      const failed = await harness.folder.push();
      expect(failed.ok, JSON.stringify(failed)).toBe(true);
      if (!failed.ok) return;
      expect(failed.value.catch_up.failed).toMatch(/500/);
      expect(
        failed.value.pull,
        "a push pulled from a copy it could not hydrate",
      ).toBeNull();
      expect(read(harness, "aged.md")).toContain("as it was");

      const next = await harness.folder.push();
      expect(
        next.ok,
        `the push after a failed hydration failed too: ${JSON.stringify(next)}`,
      ).toBe(true);
      if (!next.ok) return;
      expect(next.value.hydrated?.items).toBe(2);
      expect(read(harness, "aged.md")).toContain("changed elsewhere");
    });

    it("keeps every file through a hydration that stopped part way, and pulls nothing from its copy", async () => {
      const later = "01a00000-0000-7000-8000-0000000000c5";
      let dropping = false;
      harness = await folderHarness("folder-push-partial", {
        items: {
          "core.note": [
            {
              item: {
                id,
                version: 1,
                properties: { title: "first", body: "given first" },
              },
            },
            {
              item: {
                id: later,
                version: 1,
                properties: { title: "later", body: "still arriving" },
              },
            },
          ],
        },
        events: [
          copyLiveReplay("1", []),
          agedOut,
          copyHeadRead("900"),
          copyHeadRead("900"),
          copyLiveReplay("900", []),
        ],
        pageSize: 1,
        drop: () => dropping,
      });
      scriptFolderWrites(harness);
      // A push sends what placing the files queued, so nothing below is
      // left from before the hydration.
      expect((await harness.folder.push()).ok).toBe(true);
      expect(read(harness, "later.md")).toContain("still arriving");

      dropping = true;
      const sent = harness.server.requests.length;
      const stopped = await harness.folder.push();
      expect(stopped.ok, JSON.stringify(stopped)).toBe(true);
      if (!stopped.ok) return;
      expect(stopped.value.catch_up.failed).not.toBeNull();
      expect(
        stopped.value.pull,
        "a push pulled from a copy its hydration had filled only part way",
      ).toBeNull();
      const pulled = await harness.folder.pull();
      expect(
        pulled.ok ? "pulled" : pulled.refusal.code,
        "a pull read a copy still filling as the server's whole slice",
      ).toBe("hydration_incomplete");
      expect(
        read(harness, "later.md"),
        "an item the copy had not been given yet was read as one the server deleted",
      ).toContain("still arriving");
      expect(
        harness.server.requests
          .slice(sent)
          .filter(isContentWrite)
          .map((request) => `${request.method} ${request.pathname}`),
        "a partial copy sent a write",
      ).toEqual([]);

      // The witness: a pull of a whole copy takes away the file of an item
      // that left the folder's states.
      dropping = false;
      harness.items["core.note"]![1]!.item = {
        id: later,
        version: 2,
        state: "trashed",
        properties: { title: "later", body: "still arriving" },
      };
      const whole = await harness.folder.push();
      expect(whole.ok, JSON.stringify(whole)).toBe(true);
      expect(
        existsSync(join(harness.dir, "later.md")),
        `a pull of a whole copy kept the file of an item that left, so the check above shows nothing: ${JSON.stringify(whole)}`,
      ).toBe(false);
    });
  });

  it("pulls at a push that cannot reach the server, and says the catch-up failed", async () => {
    const id = "01a00000-0000-7000-8000-0000000000c4";
    harness = await folderHarness("folder-push-offline", {
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "offline", body: "as it was" },
            },
          },
        ],
      },
      events: [
        copyLiveReplay("2", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              id,
              version: 2,
              properties: { title: "offline", body: "changed elsewhere" },
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    expect(existsSync(join(harness.dir, "offline.md"))).toBe(false);

    await harness.server.offline();
    const offline = await harness.folder.push();
    await harness.server.online();
    expect(
      offline.ok,
      `a push that could not reach the server failed rather than writing out what it holds: ${JSON.stringify(offline)}`,
    ).toBe(true);
    if (!offline.ok) return;
    expect(offline.value.catch_up.failed).toMatch(
      /^request to http:\/\/127\.0\.0\.1:\d+ failed: /,
    );
    expect(
      offline.value.exit,
      "a push that could not catch up ended 0, so nothing told a script to try again",
    ).toBe(3);
    expect(offline.value.pull?.written).toBe(1);
    expect(read(harness, "offline.md")).toContain("as it was");

    // The witness: the same push online catches up.
    const online = await harness.folder.push();
    expect(online.ok, JSON.stringify(online)).toBe(true);
    if (!online.ok) return;
    expect(online.value.catch_up.caught_up?.applied).toBe(1);
    expect(read(harness, "offline.md")).toContain("changed elsewhere");
  });

  it("sends the placement of each file a push writes in the push, and counts it", async () => {
    const edges = new EdgeDoor();
    harness = await folderHarness("placement-in-the-push", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055a1",
              properties: { title: "One", body: "made elsewhere\n" },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055a2",
              properties: { title: "Two", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness, { edges });
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.pull?.written).toBe(2);
    expect(
      pushed.value.drain.answered,
      "the placements the pull queued were left for the next push",
    ).toBe(2);
    expect(placedPaths(edges)).toEqual(["One.md", "Two.md"]);
    const status = await harness.folder.status();
    expect(status.ok && status.value.files.map((file) => file.status)).toEqual([
      "in_step",
      "in_step",
    ]);
    const again = await harness.folder.push();
    expect(
      again.ok && [again.value.drain.answered, again.value.pull?.written],
    ).toEqual([0, 0]);
  });

  it("leaves the placements of the files a push wrote waiting where it could not reach the server, and sends them at the next push", async () => {
    const edges = new EdgeDoor();
    harness = await folderHarness("placement-push-offline", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055b1",
              properties: { title: "Offline", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness, { edges });
    await harness.server.offline();
    const offline = await harness.folder.push();
    await harness.server.online();
    expect(offline.ok, JSON.stringify(offline)).toBe(true);
    if (!offline.ok) return;
    expect(offline.value.catch_up.failed).toMatch(
      /^request to http:\/\/127\.0\.0\.1:\d+ failed: /,
    );
    expect(offline.value.pull?.written).toBe(1);
    expect(offline.value.drain.answered).toBe(0);
    const waiting = await harness.folder.status();
    expect(waiting.ok && waiting.value.files).toMatchObject([
      { path: "Offline.md", status: "waiting", waits: ["placement"] },
    ]);
    expect(placedPaths(edges)).toEqual([]);

    const online = await harness.folder.push();
    expect(online.ok, JSON.stringify(online)).toBe(true);
    if (!online.ok) return;
    expect(online.value.drain.answered).toBe(1);
    expect(placedPaths(edges)).toEqual(["Offline.md"]);
    const settled = await harness.folder.status();
    expect(
      settled.ok && settled.value.files.map((file) => file.status),
    ).toEqual(["in_step"]);
  });

  it("leaves the placements waiting where the server fails them as the push sends them, and sends them at the next push", async () => {
    const edges = new EdgeDoor();
    let failing = true;
    edges.placing = (edge) =>
      failing && edge.edge_type === "in-folder"
        ? refusal(503, "unavailable", "Try again")
        : undefined;
    harness = await folderHarness("placement-push-failing", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055c1",
              properties: { title: "Elsewhere", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness, { edges });
    put(harness, "Here.md", "---\ntitle: Here\n---\nmade here\n");
    const failed = await harness.folder.push();
    expect(failed.ok, JSON.stringify(failed)).toBe(true);
    if (!failed.ok) return;
    expect(failed.value.pull?.written).toBe(1);
    expect(failed.value.drain.unavailable).toBeTruthy();
    expect(
      postedEdges(harness),
      "the push asked the server that failed it to take the placements again",
    ).toBe(1);
    const waiting = await harness.folder.status();
    expect(
      waiting.ok && waiting.value.files.map((file) => file.status),
    ).toEqual(["waiting", "waiting"]);

    failing = false;
    const next = await harness.folder.push();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    expect(placedPaths(edges)).toEqual(["Elsewhere.md", "Here.md"]);
    const settled = await harness.folder.status();
    expect(
      settled.ok && settled.value.files.map((file) => file.status),
    ).toEqual(["in_step", "in_step"]);
  });

  it("does not drain again after a push whose first drain a refused credential stopped", async () => {
    harness = await folderHarness("placement-push-credential", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055e1",
              properties: { title: "Elsewhere", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    const edges = new EdgeDoor();
    harness.server.answer("POST", "/items", answers.unauthorized());
    scriptFolderWrites(harness, { edges });
    put(harness, "Here.md", "---\ntitle: Here\n---\nmade here\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the first drain met the refusal and the pull wrote a file.
    expect(pushed.value.drain.stopped).toBeTruthy();
    expect(pushed.value.exit).toBe(5);
    expect(pushed.value.pull?.written).toBe(1);
    expect(
      postedEdges(harness),
      "the push drained again with a credential the server refused",
    ).toBe(0);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Elsewhere.md"),
    ).toMatchObject({ status: "waiting", waits: ["placement"] });
  });

  it("does not drain again after a push whose first drain left a write undelivered", async () => {
    harness = await folderHarness("placement-push-undelivered", {
      settings: { query: { types: ["core.note", "core.file"] } },
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055f1",
              properties: { title: "Elsewhere", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "photo.png"), Buffer.from("png bytes"));
    expect((await harness.folder.scan()).ok).toBe(true);
    const cache = join(harness.dir, ".marfa", "core.sqlite.blobs");
    const held = readdirSync(cache, { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => join(entry.parentPath, entry.name));
    expect(held.length, "no bytes were cached to make unreadable").toBe(1);
    chmodSync(held[0]!, 0o000);
    try {
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(pushed.value.drain.undelivered).toBeGreaterThan(0);
      expect(pushed.value.exit).toBe(3);
      expect(pushed.value.drain.unavailable).toBeNull();
      expect(pushed.value.drain.stopped).toBeNull();
      expect(pushed.value.pull?.written).toBe(1);
      expect(
        postedEdges(harness),
        "the push drained again with a write it could not deliver",
      ).toBe(0);
    } finally {
      chmodSync(held[0]!, 0o600);
    }
    const next = await harness.folder.push();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    expect(placedPaths(edges)).toContain("Elsewhere.md");
  });

  it("leaves the writes a rate limit refused for the next push, without waiting", async () => {
    harness = await folderHarness("push-leaves-rate-limited");
    let attempts = 0;
    scriptFolderWrites(harness, {
      creating: (answer) => {
        attempts += 1;
        // The second create meets the limit once.
        return attempts === 2 ? answers.rateLimited(300) : answer;
      },
    });
    for (const title of ["One", "Two", "Three"]) {
      put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
    }
    // The command waits after its sync ended, for longer than this test lasts.
    const waiting = harness.folder.hold(["folders", "push", harness.dir]);
    try {
      await vi.waitFor(
        () =>
          expect(waiting.stderr).toContain(
            "the server is limiting requests; waiting 300s",
          ),
        { timeout: 60_000, interval: 50 },
      );
      expect(attempts, "the sync drained again").toBe(2);

      const next = await harness.folder.push();
      expect(next.ok, JSON.stringify(next)).toBe(true);
      if (!next.ok) return;
      expect(waiting.running()).toBe(true);
      expect(next.value.scan.waiting).toBe(2);
      expect([next.value.drain.undelivered, next.value.exit]).toEqual([0, 0]);
    } finally {
      await waiting.stop();
    }
    expect([...new Set(sentTitles(harness))].sort()).toEqual([
      "One",
      "Three",
      "Two",
    ]);
  });

  /** Refuses the first read of an item once `limit` is called, and the event stream after it, as a limit on the key's requests does; the stream otherwise replays what the folder wrote. */
  async function readsLimited(label: string) {
    const edges = new EdgeDoor();
    harness = await folderHarness(label);
    let left: string[] = [];
    let refused = 0;
    const answered = (path: string, answer: Answer): Answer => {
      if (left[0] !== path) return answer;
      left.shift();
      refused += 1;
      return answers.rateLimited(1);
    };
    scriptFolderWrites(harness, {
      edges,
      reading: (answer) => answered("item", answer),
    });
    harness.server.copyAnswer("GET", "/events", () =>
      answered(
        "events",
        copyLiveReplay(String(edges.events.length + 1), edges.events),
      ),
    );
    return {
      folder: harness,
      limit: () => {
        left = ["item", "events"];
      },
      refused: () => refused,
    };
  }

  it("does not take a server for a restored one when a rate limit refuses the read of an item it just made", async () => {
    const { folder, limit, refused } = await readsLimited(
      "push-read-back-limited",
    );
    limit();
    put(folder, "One.md", "---\ntitle: One\n---\nOne\n");

    const pushed = await folder.folder.push();

    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(refused(), "the read of the item was not limited").toBe(2);
    expect([
      pushed.value.exit,
      pushed.value.scan.created,
      pushed.value.drain.undelivered,
      pushed.value.drain.retry_after_seconds,
    ]).toEqual([0, 1, 0, null]);
    expect(sentTitles(folder)).toEqual(["One"]);
  });

  const inBody = (text: string) => text.replace("\nOne\n", "\nOne more\n");
  const inTitle = (text: string) => text.replace("title: One", "title: Uno");
  const inTags = (text: string) =>
    text.replace("title: One", "title: One\ntags:\n  - red");
  const EDITS = [
    ["body", inBody],
    ["title", inTitle],
    ["body and tags", (text: string) => inTags(inBody(text))],
  ] as const;
  it.each(EDITS)(
    "does not take a server for a restored one when a rate limit refuses the read of an item whose %s it just edited",
    async (_edited, edited) => {
      const { folder, limit, refused } = await readsLimited(
        "push-edit-read-limited",
      );
      put(folder, "One.md", "---\ntitle: One\n---\nOne\n");
      expect((await folder.folder.push()).ok).toBe(true);
      limit();
      const before = read(folder, "One.md");
      put(folder, "One.md", edited(before));
      expect(read(folder, "One.md")).not.toBe(before);

      const pushed = await folder.folder.push();

      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      expect(refused(), "the read of the item was not limited").toBe(2);
      expect([pushed.value.exit, pushed.value.drain.undelivered]).toEqual([
        0, 0,
      ]);
    },
  );

  it("ends 3 and says so while a rate limit leaves writes undelivered, and counts them waiting", async () => {
    harness = await folderHarness("push-rate-limit-undelivered");
    scriptFolderWrites(harness, { creating: () => answers.rateLimited() });
    for (const title of ["One", "Two"]) {
      put(harness, `${title}.md`, `---\ntitle: ${title}\n---\n${title}\n`);
    }
    const first = await harness.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    expect(first.value.scan.created).toBe(2);
    expect(
      [first.value.drain.undelivered, first.value.exit],
      "a push that left writes undelivered ended 0",
    ).toEqual([2, 3]);

    const second = await harness.folder.push();
    expect(second.ok, JSON.stringify(second)).toBe(true);
    if (!second.ok) return;
    expect(
      [
        second.value.scan.unchanged,
        second.value.scan.waiting,
        second.value.drain.undelivered,
        second.value.exit,
      ],
      "files whose writes the server never took were counted unchanged",
    ).toEqual([0, 2, 2, 3]);

    const said = await harness.folder.pushTextWithExit();
    expect(said.ok, JSON.stringify(said)).toBe(true);
    if (!said.ok) return;
    expect(said.value.exit).toBe(3);
    expect(said.value.text).toContain("0 unchanged");
    expect(said.value.text).toContain(
      "2 already waiting to be sent from an earlier scan, so not counted as created or updated here",
    );
    expect(said.value.text).toContain("2 change(s) not delivered");
    expect(said.value.text).toContain("the server asked for 2s");
  });

  it("counts a file whose create died unchanged, not waiting", async () => {
    harness = await folderHarness("scan-dead-not-waiting");
    scriptFolderWrites(harness, {
      creating: () =>
        ({ kind: "json", status: 200, body: "not json at all" }) as Answer,
    });
    put(harness, "One.md", "---\ntitle: One\n---\nOne\n");
    let dead = false;
    let waited = false;
    for (let pass = 0; pass < 8 && !dead; pass += 1) {
      const pushed = await harness.folder.push();
      expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      if (!pushed.ok) return;
      waited ||= pushed.value.scan.waiting === 1;
      dead = pushed.value.drain.verdicts.some(
        (entry) => entry.verdict === "dead",
      );
    }
    // The witness: before it died, the create was counted waiting.
    expect([waited, dead]).toEqual([true, true]);
    const after = await harness.folder.push();
    expect(after.ok, JSON.stringify(after)).toBe(true);
    if (!after.ok) return;
    expect(
      [after.value.scan.unchanged, after.value.scan.waiting],
      "a file whose write died was counted waiting",
    ).toEqual([1, 0]);
  });

  it("sends again when the Retry-After a rate limit named is over, without waiting for a change", async () => {
    harness = await folderHarness("watch-waits-out-rate-limit");
    // A monotonic clock, so an adjustment of the wall clock cannot move the gap this measures.
    const attempts: number[] = [];
    scriptFolderWrites(harness, {
      creating: (answer) => {
        attempts.push(performance.now());
        return attempts.length === 1 ? answers.rateLimited() : answer;
      },
    });
    put(harness, "One.md", "---\ntitle: One\n---\nOne\n");
    const watching = harness.folder.watchText();
    try {
      // How long the watch takes to start is not what this measures.
      await vi.waitFor(
        () => expect(attempts, watching.stderr).toHaveLength(1),
        { timeout: 60_000, interval: 100 },
      );
      // The limit names 2 seconds; without the pause, the pass a tick later sends again. The bound is generous so a loaded machine meets it.
      await vi.waitFor(
        () => expect(attempts, watching.stderr).toHaveLength(2),
        { timeout: 40_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      attempts[1]! - attempts[0]!,
      "the watch sent again before the wait the rate limit named",
    ).toBeGreaterThanOrEqual(1900);
    expect(watching.stdout).toContain(
      "the server is limiting requests; waiting 2s",
    );
    expect(watching.stdout).not.toContain("cannot reach the server");
  });

  it("says the server is limiting requests, not that it cannot be reached, when its changes stream is limited", async () => {
    harness = await folderHarness("watch-stream-rate-limit", {
      events: [answers.rateLimited(), copyHeadRead("1")],
    });
    scriptFolderWrites(harness);
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () =>
          expect(watching.stdout).toContain(
            "the server is limiting requests; waiting 2s",
          ),
        { timeout: 60_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(watching.stdout).not.toContain("cannot reach the server");
  });

  it("does not say the server is limiting requests when it answers 503 with a Retry-After", async () => {
    harness = await folderHarness("watch-unavailable-retry-after");
    let attempts = 0;
    scriptFolderWrites(harness, {
      creating: (answer) => {
        attempts += 1;
        return attempts === 1
          ? ({
              kind: "json",
              status: 503,
              headers: { "retry-after": "2" },
              body: {
                error: {
                  code: "service_unavailable",
                  message: "Try again shortly",
                },
              },
            } as Answer)
          : answer;
      },
    });
    put(harness, "One.md", "---\ntitle: One\n---\nOne\n");
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () => expect(attempts, watching.stderr).toBeGreaterThanOrEqual(2),
        { timeout: 60_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(watching.stdout).not.toContain("the server is limiting requests");
  });

  it("reports a placement the server refuses in the push's second drain, and does not send it again", async () => {
    const edges = new EdgeDoor();
    edges.placing = (edge) =>
      edge.edge_type === "in-folder"
        ? refusal(
            403,
            "edge_type_not_permitted",
            "Write access to edge type denied",
          )
        : undefined;
    harness = await folderHarness("placement-push-refused", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000055a4",
              properties: { title: "Elsewhere", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness, { edges });
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.pull?.written).toBe(1);
    expect(
      pushed.value.drain.verdicts.map((entry) => [entry.kind, entry.verdict]),
    ).toEqual([["create_edge", "refused"]]);
    expect(placedPaths(edges)).toEqual([]);
    const next = await harness.folder.push();
    expect(next.ok, JSON.stringify(next)).toBe(true);
    expect(postedEdges(harness), "a refused placement was sent again").toBe(1);
  });

  it("makes an edge between two files that arrive together", async () => {
    harness = await folderHarness("folder-links-same-scan");
    scriptFolderWrites(harness);
    // The walk returns them sorted, so one is reached before the other is bound.
    put(
      harness,
      "alpha.md",
      '---\ntitle: Alpha\nchild-of: "[[omega]]"\n---\nsee [[omega]]\n',
    );
    put(harness, "omega.md", "---\ntitle: Omega\n---\nsee [[alpha]]\n");
    expect((await harness.folder.push()).ok).toBe(true);

    const creates = sentCreates(harness);
    expect(
      creates.length,
      "the two files never became items, so there is nothing for an edge to join",
    ).toBe(2);
    const id = (title: string): string =>
      String(
        creates.find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );
    const [alpha, omega] = [id("Alpha"), id("Omega")];
    expect(
      sentEdgeWrites(harness).sort(),
      "a link or a line naming a file that arrived in the same scan never became an edge, and no later scan retries it because both files are unchanged from then on",
    ).toEqual(
      [
        `create ${alpha} references ${omega}`,
        `create ${omega} references ${alpha}`,
        `create ${omega} parent-of ${alpha}`,
      ].sort(),
    );
  });

  it("carries body links to edges, and an edge no link names to a line", async () => {
    harness = await folderHarness("folder-links");
    scriptFolderWrites(harness);
    put(harness, "target.md", "---\ntitle: Target\n---\nthe other end\n");
    // Scanned first, so the link below names a file the folder already holds.
    expect((await harness.folder.scan()).ok).toBe(true);
    put(
      harness,
      "source.md",
      "---\ntitle: Source\n---\nsee [[target]] for more\n",
    );
    put(harness, "shows.md", "---\ntitle: Shows\n---\n![[target]]\n");
    expect((await harness.folder.push()).ok).toBe(true);

    const queued = await harness.folder.device().queue();
    expect(queued.ok).toBe(true);
    if (!queued.ok) return;
    const edges = withoutPlacements(harness, queued.value).filter(
      (row) => row.kind === "create_edge",
    );
    expect(
      edges.map(
        (row) =>
          sentCreates(harness!).find((sent) => sent.id === row.item_id)
            ?.properties,
      ),
      "a link in the body did not become an edge, or an embed did",
    ).toEqual([expect.objectContaining({ title: "Source" })]);

    const bound = queued.value.find(
      (row) => row.kind === "create_item" && row.item_id === edges[0]?.to_id,
    );
    expect(
      bound,
      "the edge points at something this folder did not create, so the link resolved to the wrong item",
    ).toBeDefined();

    // And the other direction, with a witness that it ran: an edge the file does not mention is what makes the folder add one.
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      bodyOf(harness, "source.md"),
      "the link went from the file when the item was written back, so an edge a folder made disappears from the note that made it",
    ).toContain("[[target]]");
    expect(
      frontOf(harness, "source.md"),
      "an edge the body links was repeated as a line",
    ).not.toContain("references");

    second = await folderHarness("folder-edges-to-links", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000a1",
              properties: { title: "from-server", body: "no link here\n" },
              edges: {
                references: {
                  data: [
                    {
                      id: "01a00000-0000-7000-8000-0000000000e1",
                      from_id: "01a00000-0000-7000-8000-0000000000a1",
                      to_id: "01a00000-0000-7000-8000-0000000000a2",
                      edge_type: "references",
                      properties: {},
                      version: 1,
                      created_at: "2026-09-18T00:00:00.000Z",
                      updated_at: "2026-09-18T00:00:00.000Z",
                    },
                  ],
                  next_cursor: null,
                },
              },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000000a2",
              properties: { title: "the-target", body: "the other end\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(second);
    const pulled = await second.folder.pull();
    expect(pulled.ok).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.written,
      "the folder wrote no files at all, so the assertion below is about a file that is not there",
    ).toBe(2);
    expect(
      frontOf(second, "from-server.md"),
      "an edge the item carries is not a line in the file, so a connection made anywhere else is invisible in the folder",
    ).toContain('references:\n  - "[[the-target]]"');
    expect(
      bodyOf(second, "from-server.md"),
      "the edge was appended to the body, which is the person's text",
    ).toBe("no link here\n");
  });
});

describe("what a folder takes", () => {
  it("excludes a dot-led directory at any depth", async () => {
    harness = await folderHarness("folder-dot-led");
    scriptFolderWrites(harness);
    put(harness, "kept.md", "---\ntitle: Kept\n---\nbody\n");
    put(harness, ".hidden/note.md", "---\ntitle: Hidden\n---\nbody\n");
    put(harness, "deep/.hidden/note.md", "---\ntitle: Deeper\n---\nbody\n");
    put(harness, "deep/kept.md", "---\ntitle: Deep kept\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);

    expect(
      sentTitles(harness).sort(),
      "a dot-led directory was pushed, and at depth is where it matters: an editor's own state, a version control directory, a cache — none of them is the person's content",
    ).toEqual(["Deep kept", "Kept"]);
  });

  it("takes only what its include list names", async () => {
    harness = await folderHarness("folder-include", {
      settings: {
        query: { types: ["core.note"] },
        include: ["Notes/", "Other/kept.md"],
      },
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-000000017001",
              properties: { title: "Elsewhere", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    put(harness, "Notes/inside.md", "---\ntitle: Inside\n---\nbody\n");
    put(harness, "Notes/deep/deeper.md", "---\ntitle: Deeper\n---\nbody\n");
    put(harness, "Other/kept.md", "---\ntitle: Kept\n---\nbody\n");
    put(harness, "Other/left.md", "---\ntitle: Left\n---\nbody\n");
    put(harness, "root.md", "---\ntitle: Root\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "the folder took a file its include list does not name, or left out one it does, so the list decides nothing",
    ).toEqual(["Deeper", "Inside", "Kept"]);
    expect(
      existsSync(join(harness.dir, "Elsewhere.md")),
      "the pull wrote a file where the include list takes nothing, so the next scan reads it as gone and deletes its item",
    ).toBe(false);
    expect(pushed.value.pull?.outside).toBe(1);
    expect(
      pushed.value.pull?.flagged,
      "the pull counted an item it did not write without naming it",
    ).toContainEqual({
      path: "Elsewhere.md",
      flag: "outside",
      reason: "the folder's lists do not take the path",
      item: "01a00000-0000-7000-8000-000000017001",
    });
    const said = await harness.folder.pullText();
    expect(said.ok && said.value).toContain(
      "Elsewhere.md is not written (item 01a00000-0000-7000-8000-000000017001): the folder's lists do not take the path",
    );
  });

  it("never takes a secret whatever its lists say", async () => {
    harness = await folderHarness("folder-secrets", {
      settings: {
        query: { types: ["core.note", "core.file"] },
        defaults: { type: "core.note" },
        include: [".env", "*.pem", "keys/", "ssh/", "*.md"],
        ignore: ["!.env", "!*.pem"],
      },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    put(harness, ".env", "TOKEN=hunter2-env\n");
    put(harness, "keys/server.pem", "hunter2-pem\n");
    put(harness, "keys/Deploy.KEY", "hunter2-key\n");
    put(harness, "keys/credentials", "hunter2-credentials\n");
    put(harness, "ssh/id_ed25519", "hunter2-ssh\n");
    // The controls: the include list reaches these, so it is the secrets alone that are refused.
    writeFileSync(
      join(harness.dir, "keys", "diagram.png"),
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 7]),
    );
    put(harness, "keys/readme.md", "---\ntitle: Readme\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTitles(harness).sort(),
      "a secret an include line names was taken, or the controls beside it were not",
    ).toEqual(["Readme", "diagram.png"]);
    expect(
      harness.server.requests.filter((request) =>
        request.body.includes("hunter2"),
      ),
      "a secret's bytes reached the server, where every machine and key that reads the folder can have them",
    ).toEqual([]);
    expect(
      pushed.ok && [...pushed.value.scan.secrets].sort(),
      "a refused secret went unnamed, so a person cannot tell why their file never arrived",
    ).toEqual([
      ".env",
      "keys/Deploy.KEY",
      "keys/credentials",
      "keys/server.pem",
      "ssh/id_ed25519",
    ]);
    const said = await harness.folder.pushText();
    expect(said.ok && said.value).toContain(
      "keys/server.pem: not taken, because its name is one a secret goes by",
    );
  });

  it("names each item it holds back at a secret's name, two at one path as two", async () => {
    const [one, two] = [
      "01a00000-0000-7000-8000-000000017101",
      "01a00000-0000-7000-8000-000000017102",
    ];
    const key = (id: string) => ({
      item: {
        id,
        type: "core.file",
        properties: {
          title: "id_rsa",
          blob_ref: hashOf(Buffer.from(`key ${id}`)),
          mime_type: "application/octet-stream",
        },
      },
    });
    harness = await folderHarness("folder-secret-items", {
      settings: { query: { types: ["core.file"] } },
      items: { "core.file": [key(one), key(two)] },
    });
    scriptFolderWrites(harness);
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.pull?.flagged
        .filter((file) => file.path === "id_rsa")
        .map((file) => [file.flag, file.item])
        .sort(),
    ).toEqual([
      ["outside", one],
      ["outside", two],
    ]);
    const said = await harness.folder.pushText();
    expect(said.ok, JSON.stringify(said)).toBe(true);
    if (!said.ok) return;
    for (const id of [one, two]) {
      expect(
        said.value,
        "two items held back at one path were said as one",
      ).toContain(`id_rsa is not written (item ${id})`);
    }
  });

  it("never takes an editor's or a download's temporary file", async () => {
    harness = await folderHarness("folder-temporary", {
      settings: { query: { types: ["core.note", "core.file"] } },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    const temporary = [
      "report.pdf.crdownload",
      "page.html.crswap",
      "archive.zip.part",
      "movie.mov.download",
      "#draft.md#",
      "notes.txt___jb_tmp___",
      "notes.txt___jb_old___",
      ".#draft.md",
      "draft.md.swp",
      "~$Budget.xlsx",
      "upload.tmp",
    ];
    for (const name of temporary) put(harness, name, `half of ${name}\n`);
    // Safari's download is a directory holding the bytes as they arrive.
    put(harness, "image.png.download/image.png", "half a picture\n");
    // The witnesses: a finished download and a note beside them are taken.
    writeFileSync(
      join(harness.dir, "report.pdf"),
      Buffer.from("%PDF-1.4\n%%EOF\n"),
    );
    put(harness, "draft.md", "---\ntitle: Draft\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      sentTitles(harness).sort(),
      "an editor's or a download's temporary file was sent as an item",
    ).toEqual(["Draft", "report.pdf"]);
    expect(
      harness.server.requests.filter((request) =>
        request.body.includes("half"),
      ),
    ).toEqual([]);
  });

  it("ignores what its ignore list names", async () => {
    harness = await folderHarness("folder-ignore", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    put(harness, "gone.md", "---\ntitle: Gone\n---\nbody\n");
    put(harness, "drafts/draft.md", "---\ntitle: Draft\n---\nbody\n");
    put(harness, "kept.md", "---\ntitle: Kept\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const draft = idIn(harness, "drafts/draft.md");
    expect(draft).toBeDefined();

    const sent = scriptFolderChanges(harness);
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") + "ignore:\n  - drafts/\n",
    );
    writeFileSync(
      join(harness.dir, "drafts", "draft.md"),
      read(harness, "drafts/draft.md") + "edited while ignored\n",
    );
    put(harness, "drafts/new.md", "---\ntitle: New draft\n---\nbody\n");
    // The witness: a file taken away in the same scan is journaled, so a
    // count of none below is the ignore list, not a scan that journals
    // nothing.
    rmSync(join(harness.dir, "gone.md"));
    const updates = sentUpdates(harness).length;
    const ignoring = await harness.folder.push();
    expect(ignoring.ok, JSON.stringify(ignoring)).toBe(true);
    if (!ignoring.ok) return;
    expect(sent).toEqual([{ version: 1, ignore: ["drafts/"] }]);
    expect(
      sentTitles(harness),
      "a new file in a directory the ignore list names was sent",
    ).not.toContain("New draft");
    expect(
      sentUpdates(harness).slice(updates),
      "an edit of a file the ignore list names was sent",
    ).toEqual([]);
    expect(
      [ignoring.value.scan.missing, ignoring.value.scan.unreached],
      "a file the list stopped taking was journaled as deleted, so a new ignore line trashes every item it covers",
    ).toEqual([1, 1]);
    expect(
      ignoring.value.pull?.outside,
      "the pull wrote into a directory the ignore list names, or said nothing of the item it did not write",
    ).toBe(1);
    expect(read(harness, "drafts/draft.md")).toContain("edited while ignored");

    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8").replace(
        /ignore:\n(\s*- .*\n)+/,
        "ignore: []\n",
      ),
    );
    const taken = await harness.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    if (!taken.ok) return;
    expect(taken.value.scan.unreached).toBe(0);
    expect(sentUpdates(harness).map((update) => update.id)).toContain(draft);
    expect(sentTitles(harness)).toContain("New draft");
    expect(idIn(harness, "drafts/draft.md")).toBe(draft);
  });

  it("keeps a bound file at the top that a line naming only directories does not take", async () => {
    harness = await folderHarness("folder-top-unreached", {
      events: [copyLiveReplay("1", [])],
    });
    scriptFolderWrites(harness);
    put(harness, "top.md", "---\ntitle: Top\n---\nbody\n");
    put(harness, "deep/inner.md", "---\ntitle: Inner\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const top = idIn(harness, "top.md");
    expect(top).toBeDefined();

    scriptFolderChanges(harness);
    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8") + 'include:\n  - "*/"\n',
    );
    writeFileSync(
      join(harness.dir, "top.md"),
      read(harness, "top.md") + "edited while not taken\n",
    );
    const updates = sentUpdates(harness).length;
    const narrowed = await harness.folder.push();
    expect(narrowed.ok, JSON.stringify(narrowed)).toBe(true);
    if (!narrowed.ok) return;
    expect([
      narrowed.value.scan.missing,
      narrowed.value.scan.unreached,
    ]).toEqual([0, 1]);
    expect(sentUpdates(harness).slice(updates)).toEqual([]);
    expect(read(harness, "top.md")).toContain("edited while not taken");
    expect(idIn(harness, "top.md")).toBe(top);

    writeFileSync(
      settingsFile(harness),
      readFileSync(settingsFile(harness), "utf8").replace(
        /include:\n(\s*- .*\n)+/,
        "include: []\n",
      ),
    );
    const taken = await harness.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    if (!taken.ok) return;
    expect(taken.value.scan.unreached).toBe(0);
    expect(sentUpdates(harness).map((update) => update.id)).toContain(top);
    expect(idIn(harness, "top.md")).toBe(top);
  });

  it("reaches a dot-led path its include list names", async () => {
    harness = await folderHarness("folder-include-dot-led", {
      settings: {
        query: { types: ["core.note"] },
        include: [".notes/", "*.md"],
      },
    });
    scriptFolderWrites(harness);
    put(harness, ".notes/idea.md", "---\ntitle: Idea\n---\nbody\n");
    put(harness, ".notes/deep/more.md", "---\ntitle: More\n---\nbody\n");
    put(harness, ".cache/stale.md", "---\ntitle: Stale\n---\nbody\n");
    put(harness, "plain.md", "---\ntitle: Plain\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentTitles(harness).sort(),
      "a dot-led directory an include line names was not walked, or one no line names was",
    ).toEqual(["Idea", "More", "Plain"]);
    expect(
      idIn(harness, ".notes/idea.md"),
      "the pull did not write the id back into a file under a dot-led directory the list takes",
    ).toBeDefined();
    const again = await harness.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(
      again.ok && [again.value.scan.created, again.value.scan.missing],
      "a file the pull wrote under the dot-led directory was read back as new or gone",
    ).toEqual([0, 0]);
  });

  it("takes nothing under a dot-led directory a negated include line names", async () => {
    harness = await folderHarness("folder-include-negated", {
      settings: {
        query: { types: ["core.note"] },
        include: ["*", "!.git/"],
      },
    });
    scriptFolderWrites(harness);
    put(harness, ".git/notes.md", "---\ntitle: Hidden\n---\nbody\n");
    put(harness, "plain.md", "---\ntitle: Plain\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    // The witness: the file beside it is taken.
    expect(
      sentTitles(harness),
      "a file under a directory a `!` line names was taken",
    ).toEqual(["Plain"]);
  });

  it("writes nothing under a dot-led directory its walk does not enter", async () => {
    const id = "01a00000-0000-7000-8000-0000000018a1";
    const placed = (include: string[]) => ({
      settings: {
        query: { types: ["core.note"] },
        include,
        first_placement: { "core.note": ".notes/.hidden" },
      },
      items: {
        "core.note": [
          { item: { id, properties: { title: "Placed", body: "b\n" } } },
        ],
      },
    });
    // The witness: where both dot-led names are included, the file is
    // written there.
    const both = await folderHarness(
      "folder-dot-led-both",
      placed([".notes/", ".hidden/"]),
    );
    try {
      expect((await both.folder.pull()).ok).toBe(true);
      expect(existsSync(join(both.dir, ".notes/.hidden/Placed.md"))).toBe(true);
    } finally {
      await both.stop();
    }
    harness = await folderHarness("folder-dot-led-one", placed([".notes/"]));
    scriptFolderWrites(harness);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      existsSync(join(harness.dir, ".notes/.hidden/Placed.md")),
      "a pull wrote under a dot-led directory no scan walks, where the next scan would read it as gone",
    ).toBe(false);
  });

  it("names the file a conflicted edit's text went to, in a push", async () => {
    const id = "01a00000-0000-7000-8000-0000000055a7";
    let door: FolderDoor | undefined;
    harness = await folderHarness("folder-conflict-push-copy", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Note", body: "as read\n" } } },
        ],
      },
      events: [copiesAsTheyArrive(() => door)],
    });
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    door?.update(id, { properties: { body: "theirs\n" }, version: 1 });
    put(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("as read", "mine"),
    );
    const pushed = await harness.folder.pushText();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(read(harness, "Note (2).md")).toContain("mine");
    expect(
      pushed.value
        .split("\n")
        .filter((line) => line.includes("changed in two places")),
      pushed.value,
    ).toEqual([
      "Note.md changed in two places; its item keeps the other change, and Note (2).md holds yours",
    ]);
  });

  it("says in a watch the file a conflicted copy became, once it is one", async () => {
    const id = "01a00000-0000-7000-8000-0000000055a8";
    let door: FolderDoor | undefined;
    const stream = new StreamFeed();
    harness = await folderHarness("folder-conflict-watch-copy", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Note", body: "as read\n" } } },
        ],
      },
      stream,
    });
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    door?.update(id, { properties: { body: "theirs\n" }, version: 1 });
    put(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("as read", "mine"),
    );
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toContain(
            "that is not in this directory yet",
          ),
        { timeout: 30_000, interval: 100 },
      );
      // The copy reaches the copy only once the watch has said it is not a file yet: heard sooner, the pass that reports the verdict has already written it (`folder-sync/conflict-copy-file`).
      stream.push(
        ...(door?.conflictedCopies() ?? []).map(([copyId, row]) =>
          copyItemEvent(
            "2",
            "item.created",
            wireItem({ id: copyId, version: 1, properties: row.properties }),
            { tags: row.tags },
          ),
        ),
      );
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toContain(
            "Note (2).md now holds your change to Note.md",
          ),
        { timeout: 30_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    const said = watching.stdout
      .split("\n")
      .filter((line) => /changed in two places|now holds your/.test(line));
    expect(said, watching.stdout).toHaveLength(2);
    expect(said[0]).toBe(
      "Note.md changed in two places; its item keeps the other change, and yours is in a new file that is not in this directory yet",
    );
    expect(said[1]).toBe("Note (2).md now holds your change to Note.md");
  });

  it("says a conflicted edit while watching, and that its copy is not a file yet", async () => {
    const id = "01a00000-0000-7000-8000-0000000055d1";
    harness = await folderHarness("folder-conflict-watch", {
      items: {
        "core.note": [
          {
            item: { id, properties: { title: "Note", body: "as read\n" } },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    door?.update(id, { properties: { body: "theirs\n" }, version: 1 });
    put(
      harness,
      "Note.md",
      read(harness, "Note.md").replace("as read", "mine"),
    );
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () =>
          expect(watching.stdout).toContain("Note.md changed in two places"),
        { timeout: 20_000, interval: 100 },
      );
      await laterPasses(harness);
    } finally {
      await watching.stop();
    }
    const said = watching.stdout
      .split("\n")
      .filter((line) => line.includes("changed in two places"));
    expect(said, watching.stdout).toHaveLength(1);
    expect(said[0]).toBe(
      "Note.md changed in two places; its item keeps the other change, and yours is in a new file that is not in this directory yet",
    );
    expect(door?.conflictedCopies()).toHaveLength(1);
  });

  it("says nothing for passes that only wait out a delete's grace", async () => {
    harness = await folderHarness("folder-grace-quiet");
    scriptFolderWrites(harness);
    put(harness, "going.md", "---\ntitle: Going\n---\nbody\n");
    put(harness, ".env", "TOKEN=not-a-real-one\n");
    expect((await harness.folder.push()).ok).toBe(true);
    // Gone before the watch starts, which journals it at its first pass, so no pass of the watch races the removal.
    rmSync(join(harness.dir, "going.md"));
    const watching = harness.folder.watchText();
    let quiet = "";
    try {
      await vi.waitFor(
        () => expect(watching.stdout).toContain(".env: not taken"),
        { timeout: 20_000, interval: 100 },
      );
      quiet = watching.stdout;
      // Inside the grace, which is five seconds from the pass that finds the file gone: every pass of it finds the file still gone.
      await pastSilentTurns(3_000);
      expect(
        watching.stdout,
        "a pass that only waited out the grace was told",
      ).toBe(quiet);
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toMatch(
            /0 created, 0 updated, 0 renamed, 1 deleted/,
          ),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(watching.stdout.split(".env: not taken").length - 1).toBe(1);
  });

  it("says a refused secret once while a delete waits out its grace and other passes report", async () => {
    harness = await folderHarness("folder-secret-grace-watch");
    scriptFolderWrites(harness);
    put(harness, "going.md", "---\ntitle: Going\n---\nbody\n");
    put(harness, ".env", "TOKEN=not-a-real-one\n");
    expect((await harness.folder.push()).ok).toBe(true);
    rmSync(join(harness.dir, "going.md"));
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () => expect(watching.stdout).toContain(".env: not taken"),
        { timeout: 20_000, interval: 100 },
      );
      // The pass under way ends, so the next file has a report of its own.
      await pastSilentTurns(1_500);
      put(harness, "fresh.md", "---\ntitle: Fresh\n---\nbody\n");
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toMatch(
            /1 created, 0 updated/,
          ),
        { timeout: 20_000, interval: 100 },
      );
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toMatch(
            /0 renamed, 1 deleted/,
          ),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      watching.stdout.split(".env: not taken").length - 1,
      `a watch said the standing secret again at a pass that reported: ${watching.stdout}`,
    ).toBe(1);
  });

  it("says a refused title lookup once while another notice changes and other passes report", async () => {
    harness = await folderHarness("folder-lookup-refused-watch", {
      lookup: () => refusal(404, "not_found", "Not found"),
    });
    scriptFolderWrites(harness);
    put(harness, "Ticket.md", "See [[Target]].\n");
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () => expect(watching.stdout).toContain("no title lookup"),
        { timeout: 20_000, interval: 100 },
      );
      put(harness, ".env", "TOKEN=not-a-real-one\n");
      await vi.waitFor(
        () =>
          expect(watching.stdout, watching.stdout).toContain(".env: not taken"),
        { timeout: 20_000, interval: 100 },
      );
      await pastSilentTurns(1_500);
      const passes = () => watching.stdout.split(" created, ").length - 1;
      const before = passes();
      put(harness, "fresh.md", "---\ntitle: Fresh\n---\nbody\n");
      await vi.waitFor(
        () => expect(passes(), watching.stdout).toBeGreaterThan(before),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      watching.stdout.split("no title lookup").length - 1,
      `a watch said the standing refusal again: ${watching.stdout}`,
    ).toBe(1);
  });

  const keptId = "01a00000-0000-7000-8000-0000000055a5";
  const otherId = "01a00000-0000-7000-8000-0000000055a6";

  async function conflictedElsewhere(label: string) {
    harness = await folderHarness(label, {
      settings: {
        query: { types: ["core.note"], filter: 'tags contains "kept"' },
      },
      items: {
        "core.note": [
          {
            item: {
              id: keptId,
              properties: { title: "Kept", body: "as read\n" },
            },
            tags: ["kept"],
          },
          {
            item: {
              id: otherId,
              properties: { title: "Other", body: "as read\n" },
            },
          },
        ],
      },
    });
    let door: FolderDoor | undefined;
    scriptFolderWrites(harness, {
      door: (made) => {
        door = made;
      },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.device().pin(otherId)).ok).toBe(true);
    door?.update(otherId, { properties: { body: "theirs\n" }, version: 1 });
    const queued = await harness.folder
      .device()
      .update(otherId, { properties: { body: "mine\n" }, version: 1 });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    return door!;
  }

  it("does not name a conflict on a write that is no file of the folder's, in a push", async () => {
    const door = await conflictedElsewhere("folder-conflict-other-push");
    const pushed = await harness!.folder.pushText();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    // The witness: the write conflicted, and a drain answered it.
    expect(door.conflictedCopies()).toHaveLength(1);
    expect(pushed.value).not.toContain("changed in two places");
    expect(pushed.value).not.toContain("not in this directory yet");
  });

  it("does not name a conflict on a write that is no file of the folder's, in a watch", async () => {
    const door = await conflictedElsewhere("folder-conflict-other-watch");
    const watching = harness!.folder.watchText();
    try {
      await vi.waitFor(() => expect(door.conflictedCopies()).toHaveLength(1), {
        timeout: 20_000,
        interval: 100,
      });
      // A pass that reports something, after the drain that answered it.
      await pastSilentTurns(1_500);
      put(harness!, "fresh.md", "---\ntitle: Fresh\ntags: [kept]\n---\nbody\n");
      await vi.waitFor(
        () => expect(watching.stdout, watching.stdout).toMatch(/1 created/),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(watching.stdout).not.toContain("changed in two places");
    expect(watching.stdout).not.toContain("not in this directory yet");
  });

  it("says a refused secret in words once while watching", async () => {
    harness = await folderHarness("folder-secret-watch");
    scriptFolderWrites(harness);
    put(harness, ".env", "TOKEN=not-a-real-one\n");
    const watching = harness.folder.watchText();
    let quiet = "";
    try {
      await vi.waitFor(
        () => expect(watching.stdout).toContain(".env: not taken"),
        { timeout: 20_000, interval: 100 },
      );
      await laterPasses(harness);
      quiet = watching.stdout;
      put(harness, "id_ed25519", "not a real key\n");
      await vi.waitFor(
        () => expect(watching.stdout).toContain("id_ed25519: not taken"),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      quiet.split(".env: not taken").length - 1,
      `a watch said the same refused secret at every pass: ${quiet}`,
    ).toBe(1);
  });

  it("does not walk into a package", async () => {
    harness = await folderHarness("folder-package", {
      settings: {
        query: { types: ["core.note"] },
        first_placement: { "core.note": "Deck.key" },
      },
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-000000017011",
              properties: { title: "Placed", body: "made elsewhere\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    put(harness, "Deck.key/Data/slide.md", "---\ntitle: Slide\n---\nbody\n");
    put(
      harness,
      "Tool.APP/Contents/readme.md",
      "---\ntitle: Tool\n---\nbody\n",
    );
    put(harness, "Thing.mystery/inner.md", "---\ntitle: Marked\n---\nbody\n");
    put(harness, "notes/note.md", "---\ntitle: Note\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness).sort(),
      "a file inside a package was sent as a note, so a presentation or an app reaches the server piece by piece",
    ).toEqual(["Marked", "Note"]);
    expect(
      pushed.value.scan.directories.map((dir) => [dir.path, dir.flag]).sort(),
      "a package the folder did not walk into was not reported, so its files are missing without a word",
    ).toEqual([
      ["Deck.key", "package"],
      ["Tool.APP", "package"],
    ]);
    expect(
      existsSync(join(harness.dir, "Deck.key", "Placed.md")),
      "the pull wrote a file inside a package",
    ).toBe(false);
    expect(pushed.value.pull?.outside).toBe(1);
  });

  it(
    "excludes a directory only while its Finder bundle bit is set",
    ON_MACOS,
    async () => {
      harness = await folderHarness("folder-finder-package");
      const rows = scriptFolderWrites(harness);
      const name = "Thing.mystery/inner.md";
      put(harness, name, "---\ntitle: Inner\n---\nordinary directory\n");
      expect((await harness.folder.push()).ok).toBe(true);
      const id = idIn(harness, name);
      expect(id).toEqual(expect.any(String));
      expect(sentTitles(harness)).toEqual(["Inner"]);

      const info = Buffer.alloc(32);
      info[8] = 0x20;
      execFileSync("xattr", [
        "-wx",
        "com.apple.FinderInfo",
        info.toString("hex"),
        join(harness.dir, "Thing.mystery"),
      ]);
      put(
        harness,
        name,
        read(harness, name).replace(
          "ordinary directory",
          "changed inside package",
        ),
      );
      const marked = await harness.folder.push();
      expect(marked.ok, JSON.stringify(marked)).toBe(true);
      expect(
        marked.ok &&
          marked.value.scan.directories.map((dir) => [dir.path, dir.flag]),
      ).toEqual([["Thing.mystery", "package"]]);
      expect(sentUpdates(harness)).toEqual([]);
      expect(rows.get(id!)?.properties.body).toBe("ordinary directory\n");

      execFileSync("xattr", [
        "-d",
        "com.apple.FinderInfo",
        join(harness.dir, "Thing.mystery"),
      ]);
      expect((await harness.folder.push()).ok).toBe(true);
      expect(sentUpdates(harness)).toContainEqual(
        expect.objectContaining({
          id,
          body: expect.objectContaining({
            properties: expect.objectContaining({
              body: "changed inside package\n",
            }),
          }),
        }),
      );
      expect(rows.get(id!)?.properties.body).toBe("changed inside package\n");
    },
  );

  it("holds the files of a directory it cannot read, and goes on with the rest", async () => {
    let changed: Record<string, unknown> = {};
    harness = await folderHarness("folder-unreadable-dir", {
      events: [
        ...checkedThenCaught(copyLiveReplay("1", [])),
        ...checkedThenCaught((): Answer =>
          copyLiveReplay("2", [copyItemEvent("2", "item.updated", changed)]),
        ),
        copyLiveReplay("2", []),
      ],
    });
    scriptFolderWrites(harness);
    put(harness, "locked/inner.txt", "inner text\n");
    put(harness, "gone.md", "---\ntitle: Gone\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const inner = sentCreates(harness).find(
      (create) =>
        (create.properties as Record<string, unknown>).body === "inner text\n",
    );
    expect(inner).toBeDefined();
    const gone = sentCreates(harness).find(
      (create) =>
        (create.properties as Record<string, unknown>).title === "Gone",
    );
    expect(gone).toBeDefined();
    changed = wireItem({
      id: String(inner?.id),
      version: 2,
      properties: {
        ...(inner?.properties as Record<string, unknown>),
        body: "changed elsewhere\n",
      },
    });
    const locked = join(harness.dir, "locked");
    chmodSync(locked, 0o000);
    try {
      rmSync(join(harness.dir, "gone.md"));
      put(harness, "after.md", "---\ntitle: After\n---\nbody\n");
      const pushed = await harness.folder.push();
      expect(
        pushed.ok,
        `one directory the walk could not read stopped the scan of every other: ${JSON.stringify(pushed)}`,
      ).toBe(true);
      if (!pushed.ok) return;
      expect(sentTitles(harness)).toContain("After");
      expect(
        pushed.value.scan.directories.map((dir) => [dir.path, dir.flag]),
      ).toEqual([["locked", "unreadable"]]);
      expect(
        [pushed.value.scan.missing, pushed.value.scan.unreached],
        "an incomplete inventory must hold missing paths outside the unread directory too",
      ).toEqual([0, 1]);
      expect(pushed.value.scan.deleted).toBe(0);
      expect(pushed.value.pull?.unwritten).toBe(2);
      expect(
        pushed.value.pull?.flagged.map((entry) => entry.path).sort(),
      ).toEqual(["gone.md", "locked/inner.txt"]);
      expect(existsSync(join(harness.dir, "gone.md"))).toBe(false);
    } finally {
      chmodSync(locked, 0o755);
    }
    const readable = await harness.folder.scan();
    expect(readable.ok, JSON.stringify(readable)).toBe(true);
    if (!readable.ok) return;
    expect(
      [readable.value.unreached, readable.value.created],
      "the file lost its binding when the pull could not write it, and came back as a second item",
    ).toEqual([0, 0]);
    expect(readable.value.missing).toBe(1);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(read(harness, "locked/inner.txt")).toBe("changed elsewhere\n");
    expect(existsSync(join(harness.dir, "gone.md"))).toBe(false);
    await pastTheGrace();
    const confirmed = await harness.folder.scan();
    expect(confirmed.ok && confirmed.value.deleted).toBe(1);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok &&
        queued.value
          .filter((entry) => entry.kind === "delete_item")
          .map((entry) => entry.item_id),
    ).toEqual([gone?.id]);
  });

  it("treats names differing only in case or Unicode form as one", async () => {
    const composed = "R\u00e9sum\u00e9";
    const decomposed = "Re\u0301sume\u0301";
    const cafe = "01a00000-0000-7000-8000-000000017025";
    const pairs = [
      ["01a00000-0000-7000-8000-000000017021", "Plan"],
      ["01a00000-0000-7000-8000-000000017022", "plan"],
      ["01a00000-0000-7000-8000-000000017023", composed],
      ["01a00000-0000-7000-8000-000000017024", decomposed],
      ["01a00000-0000-7000-8000-000000017026", "ΟΔΟΣ"],
      ["01a00000-0000-7000-8000-000000017027", "οδος"],
      ["01a00000-0000-7000-8000-000000017028", "Straße"],
      ["01a00000-0000-7000-8000-000000017029", "STRASSE"],
    ];
    harness = await folderHarness("folder-one-name", {
      items: {
        "core.note": [...pairs, [cafe, "Caf\u00e9"]].map(([id, title]) => ({
          item: { id, properties: { title, body: `${title}\n` } },
        })),
      },
    });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    const files = readdirSync(harness.dir).filter((name) =>
      name.endsWith(".md"),
    );
    for (const [id, title] of pairs) {
      expect(
        files.filter((name) => idIn(harness!, name) === id),
        `${title} has no file of its own: two names differing only in case or form were given as two paths, and one disk holds them as one file`,
      ).toHaveLength(1);
    }
    expect([pulled.value.beside, pulled.value.unwritten]).toEqual([4, 0]);

    put(
      harness,
      "Link.md",
      '---\ntitle: Link\nabout: "[[CAFE\u0301]]"\n---\nsee [[CAFE\u0301]]\n',
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.flagged).toEqual([]);
    const link = idIn(harness, "Link.md");
    expect(sentEdgeWrites(harness).sort()).toEqual([
      `create ${link} about ${cafe}`,
      `create ${link} references ${cafe}`,
    ]);
  });

  it("gives the numbered name to the item created later, whichever spelling was created first and whatever order the server lists them in", async () => {
    type Case = {
      spellings: readonly [string, string];
      earlier: 0 | 1;
      tie: boolean;
      reversed: boolean;
    };
    const cases: Case[] = [];
    for (const reversed of [false, true]) {
      for (const spellings of [
        ["ΟΔΟΣ", "οδος"],
        ["Straße", "STRASSE"],
        ["ſtar", "Star"],
      ] as const) {
        for (const earlier of [0, 1] as const) {
          cases.push({ spellings, earlier, tie: false, reversed });
        }
      }
      for (const spellings of [
        ["Plan", "plan"],
        ["plan", "Plan"],
      ] as const) {
        cases.push({ spellings, earlier: 0, tie: true, reversed });
      }
    }
    // The first spelling always has the lower id.
    const made = (n: number) => `01a00000-0000-7000-8000-000000${172000 + n}`;
    const expected = new Map<string, string>();
    const listed = cases.flatMap(
      ({ spellings, earlier, tie, reversed }, at) => {
        const notes = spellings.map((spelling, which) => {
          const title = `${spelling} ${at}`;
          const created =
            tie || which === earlier
              ? "2026-09-18T10:00:00.000Z"
              : "2026-09-18T10:00:01.000Z";
          return {
            title,
            item: {
              item: {
                id: made(at * 2 + which),
                created_at: created,
                properties: { title, body: `${title}\n` },
              },
            },
          };
        });
        const plain = notes[earlier];
        const numbered = notes[1 - earlier];
        expected.set(plain.item.item.id, `${plain.title}.md`);
        expected.set(numbered.item.item.id, `${numbered.title} (2).md`);
        return (reversed ? [...notes].reverse() : notes).map(
          ({ item }) => item,
        );
      },
    );
    harness = await folderHarness("folder-later-name", {
      items: { "core.note": listed },
    });
    scriptFolderWrites(harness, { edges: new EdgeDoor() });
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    const files = readdirSync(harness.dir).filter((name) =>
      name.endsWith(".md"),
    );
    const fileOf = (id: string) =>
      files.find((name) => idIn(harness!, name) === id);
    expect(
      Object.fromEntries([...expected.keys()].map((id) => [id, fileOf(id)])),
    ).toEqual(Object.fromEntries(expected));
  });

  it("keeps the plain name of a file already written when an item created earlier arrives with the same name", async () => {
    const written = {
      id: "01a00000-0000-7000-8000-000000017251",
      created_at: "2026-09-18T10:00:01.000Z",
      properties: { title: "Straße", body: "held\n" },
    };
    const arriving = {
      id: "01a00000-0000-7000-8000-000000017250",
      version: 1,
      created_at: "2026-09-18T10:00:00.000Z",
      properties: { title: "STRASSE", body: "arrived\n" },
    };
    harness = await folderHarness("folder-held-name", {
      items: { "core.note": [{ item: written }] },
      events: [
        copyReplay("2", [
          copyItemEvent("2", "item.created", wireItem(arriving)),
        ]),
      ],
    });
    scriptFolderWrites(harness, { edges: new EdgeDoor() });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      readdirSync(harness.dir).filter((name) => name.endsWith(".md")),
    ).toEqual(["Straße.md"]);
    const before = read(harness, "Straße.md");
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(read(harness, "Straße.md")).toBe(before);
    expect(idIn(harness, "Straße.md")).toBe(written.id);
    expect(idIn(harness, "STRASSE (2).md")).toBe(arriving.id);
  });

  it("writes notes that arrive with the name of a held file beside it, keeps the held file's bytes, and leaves a note placed at its path ahead of it unwritten", async () => {
    const written = {
      id: "01a00000-0000-7000-8000-000000032250",
      created_at: "2026-09-18T10:00:02.000Z",
      properties: { title: "Plan", body: "mine\n" },
    };
    const placedId = "01a00000-0000-7000-8000-000000032253";
    const placedRow: WireItemOptions = {
      id: placedId,
      created_at: "2026-09-18T10:00:03.000Z",
      properties: { title: "Draft", body: "placed\n" },
    };
    const laterId = "01a00000-0000-7000-8000-000000032254";
    const laterRow: WireItemOptions = {
      id: laterId,
      created_at: "2026-09-18T10:00:04.000Z",
      properties: { title: "Sketch", body: "later\n" },
    };
    const arriving = [
      {
        id: "01a00000-0000-7000-8000-000000032251",
        version: 1,
        created_at: "2026-09-18T10:00:00.000Z",
        properties: { title: "Plan", body: "first\n" },
      },
      {
        id: "01a00000-0000-7000-8000-000000032252",
        version: 1,
        created_at: "2026-09-18T10:00:01.000Z",
        properties: { title: "plan", body: "second\n" },
      },
    ];
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-held-beside", {
      items: {
        "core.note": [
          { item: written },
          { item: placedRow },
          { item: laterRow },
        ],
      },
      hydrate: false,
      events: [edges.stream()],
    });
    // Older than the placement the first pull gives the written note, so it ranks first for any path both claim.
    const placement = {
      id: "01a00000-0000-7000-8000-0000000322e0",
      from_id: placedId,
      to_id: harness.settings.id,
      edge_type: "in-folder",
      created_at: "2026-09-01T00:00:00.000Z",
      properties: { path: "Draft.md" },
    };
    // Newer than the written note's placement, so the written note ranks first.
    const later = {
      id: "01a00000-0000-7000-8000-0000000322e1",
      from_id: laterId,
      to_id: harness.settings.id,
      edge_type: "in-folder",
      created_at: "2026-10-01T00:00:00.000Z",
      properties: { path: "Sketch.md" },
    };
    edges.hold(placement).hold(later);
    placedRow.edges = {
      "in-folder": {
        data: [wireEdge(edges.edges.get(placement.id)!)],
        next_cursor: null,
      },
    };
    laterRow.edges = {
      "in-folder": {
        data: [wireEdge(edges.edges.get(later.id)!)],
        next_cursor: null,
      },
    };
    scriptFolderWrites(harness, { edges });
    expect((await harness.folder.hydrate()).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(idIn(harness, "Plan.md")).toBe(written.id);
    expect(idIn(harness, "Draft.md")).toBe(placedId);
    expect(idIn(harness, "Sketch.md")).toBe(laterId);
    expect(edges.placements(harness.settings.id).get(written.id)).toBe(
      "Plan.md",
    );
    const broken = "---\ntitle: [unclosed\n---\nthe person's words\n";
    put(harness, "Plan.md", broken);
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Plan.md")?.status,
    ).toBe("held");

    edges.relocate(laterId, harness.settings.id, "Plan.md");
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const numbered = await harness.folder.pull();
    expect(numbered.ok, JSON.stringify(numbered)).toBe(true);
    if (!numbered.ok) return;
    expect([numbered.value.beside, numbered.value.unwritten]).toEqual([1, 0]);
    expect(
      idIn(harness, "Plan (2).md"),
      "a note placed at the held file's path after its item was not written beside it",
    ).toBe(laterId);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(edges.placements(harness.settings.id).get(laterId)).toBe(
      "Plan (2).md",
    );

    edges.relocate(placedId, harness.settings.id, "Plan.md");
    for (const item of arriving) {
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.created",
          wireItem(item),
        ),
      );
    }
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect([pulled.value.beside, pulled.value.unwritten]).toEqual([2, 1]);
    expect(pulled.value.flagged).toContainEqual({
      path: "Plan.md",
      flag: "unwritten",
      reason: expect.stringContaining("held file is at the path"),
      item: placedId,
    });
    expect(read(harness, "Plan.md")).toBe(broken);
    expect(idIn(harness, "Plan (2).md")).toBe(laterId);
    expect(idIn(harness, "Plan (3).md")).toBe(arriving[0].id);
    expect(idIn(harness, "plan (4).md")).toBe(arriving[1].id);
    expect(
      readdirSync(harness.dir)
        .filter((name) => name.endsWith(".md"))
        .sort(),
      "a note placed at the held file's path ahead of its item was written beside it",
    ).toEqual([
      "Draft.md",
      "Plan (2).md",
      "Plan (3).md",
      "Plan.md",
      "plan (4).md",
    ]);
    expect(idIn(harness, "Draft.md")).toBe(placedId);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(edges.placements(harness.settings.id).get(placedId)).toBe("Plan.md");

    put(harness, "Plan.md", "---\ntitle: Plan\n---\nfixed\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const again = await harness.folder.pull();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(idIn(harness, "Plan.md")).toBe(placedId);
    expect(
      edges.edges.get(placement.id)?.version,
      "the device rewrote the placement another writer moved",
    ).toBe(2);
    expect(idIn(harness, "Plan (2).md")).toBe(laterId);
    expect(idIn(harness, "Plan (3).md")).toBe(arriving[0].id);
    expect(idIn(harness, "plan (4).md")).toBe(arriving[1].id);
    const mine = readdirSync(harness.dir).find(
      (name) => name.endsWith(".md") && idIn(harness!, name) === written.id,
    );
    expect(mine, "the fixed file lost its item").toBeDefined();
    expect(read(harness, mine!)).toContain("fixed\n");
  });

  it("keeps its own state in .marfa and never pushes it", async () => {
    harness = await folderHarness("folder-state", {
      settings: { query: { types: ["core.note"] }, include: [".marfa/", "*"] },
    });
    scriptFolderWrites(harness);
    put(harness, "note.md", "---\ntitle: A note\n---\nbody\n");
    put(harness, ".marfa/stray.md", "---\ntitle: Stray\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);

    expect(
      existsSync(settingsFile(harness)),
      "the folder keeps its settings somewhere other than its own directory, so the directory is not the whole of it",
    ).toBe(true);
    expect(
      existsSync(join(harness.dir, ".marfa", "core.sqlite")),
      "the folder keeps its working copy and queue somewhere other than its own directory",
    ).toBe(true);
    expect(
      sentTitles(harness),
      "the folder pushed its own state, so its mapping and its queue are items on the server",
    ).toEqual(["A note"]);
  });

  it("refuses to write a file outside the folder", async () => {
    const elsewhere = tempFolder("marfa-folder-elsewhere-");
    harness = await folderHarness("folder-outside", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000e",
              properties: { title: "note", body: "body\n" },
            },
          },
          // The control: a guard that refuses everything satisfies the assertions below, and a pull that writes nothing at all is the plausible way to write one.
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000f",
              properties: { title: "ordinary", body: "body\n" },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-000000000010",
              properties: { title: "alias", body: "written through a link\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    writeFileSync(
      join(harness.dir, "kept.md"),
      "---\ntitle: Kept\n---\nmine\n",
    );
    symlinkSync(join(harness.dir, "kept.md"), join(harness.dir, "alias.md"));
    const first = await harness.folder.pull();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    expect(
      first.value.written,
      "the pull wrote nothing at all, so a guard that refuses every path would satisfy everything below",
    ).toBeGreaterThan(0);
    expect(
      read(harness, "kept.md"),
      "an item was written through a link pointing back into the folder, so it truncated a file that belonged to another item",
    ).toContain("mine");
    expect(first.value.outside).toBe(1);
    expect(first.value.flagged).toContainEqual({
      path: "alias.md",
      flag: "outside",
      reason: "the path leads out of the folder",
      item: "01a00000-0000-7000-8000-000000000010",
    });

    mkdirSync(join(harness.dir, "out"));
    renameSync(
      join(harness.dir, "note.md"),
      join(harness.dir, "out", "note.md"),
    );
    const moved = await harness.folder.scan();
    expect(moved.ok && moved.value.renamed).toBe(1);
    renameSync(join(harness.dir, "out"), join(harness.dir, "out-real"));
    symlinkSync(elsewhere, join(harness.dir, "out"));
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      existsSync(join(elsewhere, "note.md")),
      "a file landed outside the folder, where nothing the folder does will ever find it again",
    ).toBe(false);
    expect(
      pulled.value.outside,
      "the folder declined to write out of itself and said nothing about it, so the item has no file and the report reads as though it does",
    ).toBe(2);
  });

  it("does not write over a file it never wrote", async () => {
    harness = await folderHarness("folder-unbound-file", {
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-000000000011",
              properties: { title: "note", body: "the item\n" },
            },
          },
          {
            item: {
              id: "01a00000-0000-7000-8000-000000000012",
              properties: { title: "other", body: "the other item\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    // A note made and not yet scanned. `folders pull` runs no scan of its
    // own, so this is a person who typed something and then pulled.
    put(harness, "note.md", "---\ntitle: Mine\n---\nan afternoon of it\n");

    const pulled = await harness.folder.pull();
    expect(
      pulled.ok,
      `the folder could not pull: ${JSON.stringify(pulled)}`,
    ).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.written,
      "the pull wrote nothing at all, so a folder that never writes would satisfy everything below",
    ).toBeGreaterThan(0);
    expect(
      read(harness, "note.md"),
      "the pull wrote an item over a file the folder had never written, so an afternoon's typing went with no queue row and no line in the report",
    ).toContain("an afternoon of it");
    expect(
      pulled.value.unwritten,
      "the folder left the file alone and said nothing about it, so the item it could not write reads as an ordinary quiet pull",
    ).toBeGreaterThan(0);
    expect(pulled.value.flagged).toContainEqual({
      path: "note.md",
      flag: "unwritten",
      reason: "a file the folder did not write is at the path",
      item: "01a00000-0000-7000-8000-000000000011",
    });

    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentTitles(harness)).toEqual(["Mine"]);
    expect(
      sentUpdates(harness),
      "the file went to the item that wanted its path",
    ).toEqual([]);
    expect(read(harness, "note.md")).toContain("an afternoon of it");
  });

  it("takes back a file of its own the mapping had lost", async () => {
    const rows = {
      "core.note": [
        {
          item: {
            id: "01a00000-0000-7000-8000-000000000013",
            properties: { title: "note", body: "the item\n" },
          },
        },
      ],
    };
    harness = await folderHarness("folder-recover-a", { items: rows });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const bytes = read(harness, "note.md");
    expect(bytes, "the first folder wrote nothing to copy").toContain(
      "01a00000-0000-7000-8000-000000000013",
    );

    second = await folderHarness("folder-recover-b", { items: rows });
    scriptFolderWrites(second);
    writeFileSync(join(second.dir, "note.md"), bytes);
    const pulled = await second.folder.pull();
    expect(
      pulled.ok,
      `the folder could not pull: ${JSON.stringify(pulled)}`,
    ).toBe(true);
    if (!pulled.ok) return;
    expect(
      pulled.value.unwritten,
      "the folder refused its own file because the mapping had lost it, so the item has no file and will never be given one",
    ).toBe(0);
    expect(
      pulled.value.unchanged,
      "the folder neither wrote the file nor took it back, so the assertion below is about a binding nothing made",
    ).toBe(1);

    // The binding is what this is for: without it the next scan makes the file a second item.
    const scanned = await second.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.created,
      "the file the folder had written became a second item, because nothing bound it back",
    ).toBe(0);
  });

  it("leaves a file outside its query alone", async () => {
    harness = await folderHarness("folder-outside-slice", {
      settings: { query: { types: ["core.note"] } },
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000a",
              properties: { title: "served", body: "in the slice\n" },
            },
          },
          // Without an item of a type this folder does not hold, the pull's own slice rule is never exercised.
          {
            item: {
              id: "01a00000-0000-7000-8000-00000000000b",
              type: "core.bookmark",
              properties: { title: "outside", body: "not in the slice\n" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    put(harness, "photo.png", "not text at all");
    put(harness, "inside.md", "---\ntitle: Inside\n---\nin the slice\n");
    put(
      harness,
      "typed.md",
      "---\ntitle: Typed\ntype: core.bookmark\n---\nnamed outside\n",
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.skipped,
      "a file outside the folder's slice was pushed as a note, so anything dropped in the directory becomes an item of whatever type the folder defaults to",
    ).toBe(1);
    expect(
      sentCreates(harness).map((sent) => [
        (sent.properties as Record<string, unknown>).title,
        sent.type,
      ]),
      "the file outside the slice reached the server, or a document naming a type outside it did not",
    ).toEqual([
      ["Inside", "core.note"],
      ["Typed", "core.bookmark"],
    ]);
    expect(
      pushed.value.pull?.unmatched,
      "a document pushed as a type the query does not hold was not flagged outside it",
    ).toBe(1);
    expect(
      readFileSync(join(harness.dir, "photo.png"), "utf8"),
      "the folder rewrote a file it does not carry",
    ).toBe("not text at all");

    expect(
      existsSync(join(harness.dir, "outside.md")),
      "an item of a type this folder does not hold became a file in it, so a folder declaring one type writes every type it is sent",
    ).toBe(false);
    expect(
      pushed.value.pull?.skipped,
      "the pull reported skipping nothing, so the absence above is a pull that wrote nothing at all",
    ).toBeGreaterThan(0);
    expect(
      existsSync(join(harness.dir, "served.md")),
      "the item inside the slice did not become a file either, so the folder is writing nothing rather than choosing",
    ).toBe(true);
  });
});

describe("large removals, status and size", () => {
  const noteRow = (n: number) => ({
    item: {
      id: `01a00000-0000-7000-8000-0000000004${String(n).padStart(2, "0")}`,
      version: 1,
      properties: { title: `Note ${String(n)}`, body: "body\n" },
    },
  });
  const deletes = (h: FolderHarness) =>
    h.server.requests.filter(
      (request) =>
        request.method === "DELETE" &&
        /^\/items\/[^/]+$/.test(request.pathname),
    );

  /** Six notes pushed, then three deleted from the disk. */
  async function sixLessThree(
    label: string,
    settings?: Record<string, unknown>,
  ): Promise<FolderHarness> {
    const made = await folderHarness(label, settings ? { settings } : {});
    scriptFolderWrites(made);
    for (let n = 0; n < 6; n += 1) {
      put(
        made,
        `note-${String(n)}.md`,
        `---\ntitle: Note ${String(n)}\n---\nbody\n`,
      );
    }
    expect((await made.folder.push()).ok).toBe(true);
    for (let n = 0; n < 3; n += 1) {
      rmSync(join(made.dir, `note-${String(n)}.md`));
    }
    return made;
  }

  const tight = {
    query: { types: ["core.note"] },
    defaults: { type: "core.note" },
    removal_threshold: { files: 2, fraction: 0.25 },
  };

  it("pauses a large removal made on disk", async () => {
    // The witness: at the default threshold three of six is no large
    // removal, and the deletes go once the grace runs out.
    const plain = await sixLessThree("folder-removal-plain");
    expect((await plain.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await plain.folder.push()).ok).toBe(true);
    expect(deletes(plain)).toHaveLength(3);
    await plain.stop();

    harness = await sixLessThree("folder-removal-disk", tight);
    const first = await harness.folder.push();
    expect(first.ok && first.value.scan.paused).toBe(3);
    await pastTheGrace();
    const later = await harness.folder.push();
    expect(later.ok && later.value.scan.paused).toBe(3);
    expect(
      deletes(harness),
      "a removal past the threshold was sent without being confirmed",
    ).toEqual([]);
    const said = await harness.folder.pushText();
    expect(said.ok && said.value).toContain(
      "a large removal waits: 3 delete(s) not sent",
    );
  });

  it("says a paused removal once while watching", async () => {
    harness = await sixLessThree("folder-removal-watch", tight);
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () => expect(watching.stdout).toContain("a large removal waits"),
        { timeout: 20_000, interval: 100 },
      );
      await laterPasses(harness);
    } finally {
      await watching.stop();
    }
    expect(
      watching.stdout.split("a large removal waits").length - 1,
      `a watch said the same paused removal at every pass: ${watching.stdout}`,
    ).toBe(1);
    expect(deletes(harness)).toEqual([]);
  });

  it("follows the settings' removal threshold", async () => {
    // More than one file and more than a tenth of the folder: two of six pass it where three of six passed the tighter setting above.
    harness = await sixLessThree("folder-removal-threshold", {
      ...tight,
      removal_threshold: { files: 1, fraction: 0.1 },
    });
    put(harness, "note-0.md", "---\ntitle: Note 0\n---\nbody\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok && pushed.value.scan.paused).toBe(2);
  });

  it("lets a paused removal go once confirmed, or puts it back", async () => {
    harness = await sixLessThree("folder-removal-confirm", tight);
    expect((await harness.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.deleted).toBe(3);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(deletes(harness)).toHaveLength(3);
    await harness.stop();

    harness = await sixLessThree("folder-removal-restore", tight);
    expect((await harness.folder.push()).ok).toBe(true);
    const restored = await harness.folder.restore();
    expect(restored.ok && restored.value.put_back).toBe(3);
    for (let n = 0; n < 3; n += 1) {
      expect(existsSync(join(harness.dir, `note-${String(n)}.md`))).toBe(true);
    }
    await pastTheGrace();
    expect((await harness.folder.push()).ok).toBe(true);
    expect(deletes(harness), "a removal put back was still sent").toEqual([]);
  });

  it.each([
    ["stops", "put-back-pull-crash"],
    ["fails", "put-back-pull"],
  ])(
    "keeps a restore's missing files out of the bin when its pull %s, and writes them when run again",
    async (_, fault) => {
      harness = await sixLessThree(`folder-removal-restore-${fault}`, tight);
      const first = await harness.folder.push();
      expect(first.ok && first.value.scan.paused).toBe(3);
      const restoring = withFault(fault, () => harness!.folder.restore());
      if (fault === "put-back-pull-crash") {
        await expect(restoring).rejects.toThrow(/could not be run/);
      } else {
        expect((await restoring).ok).toBe(false);
      }

      await pastTheGrace();
      for (let pass = 0; pass < 2; pass += 1) {
        const pushed = await harness.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        // The witness: the same push paused the three missing files before the restore.
        expect(
          pushed.ok && pushed.value.scan.paused,
          "a file the restore meant to put back was read as deleted",
        ).toBe(0);
      }
      expect(deletes(harness), "a removal put back was sent").toEqual([]);

      const again = await harness.folder.restore();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      for (let n = 0; n < 3; n += 1) {
        expect(existsSync(join(harness.dir, `note-${String(n)}.md`))).toBe(
          true,
        );
      }
      await pastTheGrace();
      expect((await harness.folder.push()).ok).toBe(true);
      expect(deletes(harness)).toEqual([]);

      // Once written back, a file the person deletes goes to the bin.
      rmSync(join(harness.dir, "note-0.md"));
      expect((await harness.folder.push()).ok).toBe(true);
      await pastTheGrace();
      expect((await harness.folder.push()).ok).toBe(true);
      expect(deletes(harness)).toHaveLength(1);
    },
  );

  it.each([
    ["while its removal waits", false],
    ["after a confirm left them", true],
  ])(
    "keeps a restore's missing files out of the bin when it stops between two of them %s, and writes them when run again",
    async (_, confirmed) => {
      harness = await sixLessThree("folder-removal-restore-between", tight);
      const first = await harness.folder.push();
      expect(first.ok && first.value.scan.paused).toBe(3);
      if (confirmed) {
        const early = await harness.folder.confirm();
        expect(early.ok && early.value.unsure).toHaveLength(3);
      }
      await expect(
        withFault("put-back-mark-crash=2", () => harness!.folder.restore()),
      ).rejects.toThrow(/could not be run/);

      for (let pass = 0; pass < 2; pass += 1) {
        const pushed = await harness.folder.push();
        // Two are left, which the threshold alone would let go.
        expect(pushed.ok && pushed.value.scan.paused).toBe(2);
        await pastTheGrace();
      }
      expect(deletes(harness), "a file to put back was deleted").toEqual([]);

      const again = await harness.folder.restore();
      expect(again.ok && again.value.put_back, JSON.stringify(again)).toBe(2);
      expect((await harness.folder.push()).ok).toBe(true);
      for (let n = 0; n < 3; n += 1) {
        expect(existsSync(join(harness.dir, `note-${String(n)}.md`))).toBe(
          true,
        );
      }
      expect(deletes(harness)).toEqual([]);
    },
  );

  it.each([
    ["stopped", "put-back-pull-crash"],
    ["failed", "put-back-pull"],
  ])(
    "counts each file a restore run again after one that %s writes back",
    async (_, fault) => {
      harness = await sixLessThree(`folder-removal-rerun-${fault}`, tight);
      const first = await harness.folder.push();
      expect(first.ok && first.value.scan.paused).toBe(3);
      const restoring = withFault(fault, () => harness!.folder.restore());
      if (fault === "put-back-pull-crash") {
        await expect(restoring).rejects.toThrow(/could not be run/);
      } else {
        expect((await restoring).ok).toBe(false);
      }

      const again = await harness.folder.restore();
      expect(again.ok, JSON.stringify(again)).toBe(true);
      for (let n = 0; n < 3; n += 1) {
        expect(existsSync(join(harness.dir, `note-${String(n)}.md`))).toBe(
          true,
        );
      }
      expect(
        again.ok && [again.value.put_back, again.value.not_written_back],
        "a file the second restore wrote back was not counted",
      ).toEqual([3, []]);
    },
  );

  it("lets go of a file a stopped restore did not write back once its item goes to the bin, and says until then that it waits for a pull", async () => {
    harness = await sixLessThree("folder-removal-restore-released", tight);
    const first = await harness.folder.push();
    expect(first.ok && first.value.scan.paused).toBe(3);
    await expect(
      withFault("put-back-pull-crash", () => harness!.folder.restore()),
    ).rejects.toThrow(/could not be run/);

    const waiting = await harness.folder.status();
    expect(waiting.ok, JSON.stringify(waiting)).toBe(true);
    if (!waiting.ok) return;
    const marked = waiting.value.files.filter((file) =>
      /^note-[012]\.md$/.test(file.path),
    );
    expect(
      marked.map((file) => [file.path, file.status, file.waits, file.flag]),
      "a file to be written back was said to wait for its delete",
    ).toEqual(
      [0, 1, 2].map((n) => [
        `note-${String(n)}.md`,
        "waiting",
        ["pull"],
        "put_back",
      ]),
    );

    // A report of the folder's health counts no problem for the marked files.
    expect((await harness.folder.pushSendOnly()).ok).toBe(true);
    const sent = harness.server.requests.filter(
      (request) =>
        request.method === "PUT" &&
        request.pathname === `/folders/${harness!.settings.id}/status`,
    );
    expect(
      JSON.parse(sent.at(-1)?.body ?? "{}").problems,
      "a file to be written back was counted as a problem",
    ).toEqual([]);

    for (const file of marked) {
      expect(
        (await harness.folder.device().deleteItem(file.item_id ?? "")).ok,
      ).toBe(true);
    }
    expect((await harness.folder.pull()).ok).toBe(true);
    const released = await harness.folder.status();
    expect(released.ok, JSON.stringify(released)).toBe(true);
    if (!released.ok) return;
    expect(
      released.value.files.filter((file) => /^note-[012]\.md$/.test(file.path)),
      "a binding of a file whose item went to the bin was kept",
    ).toEqual([]);
    expect(
      released.value.paused,
      "releasing the files counted toward a removal threshold",
    ).toEqual({ disk: 0, pull: 0, additions: 0, outside_query: 0 });
    for (let n = 0; n < 3; n += 1) {
      expect(existsSync(join(harness.dir, `note-${String(n)}.md`))).toBe(false);
    }
  });

  it.each([
    ["stops", "put-back-pull-crash"],
    ["fails", "put-back-pull"],
  ])(
    "keeps a held file kept to be written back out of the bin when the write-back's pull %s, and writes it at the next pull",
    async (_, fault) => {
      const id = "01a00000-0000-7000-8000-0000000005f0";
      harness = await folderHarness(`folder-held-write-back-${fault}`, {
        items: {
          "core.note": [
            { item: { id, properties: { title: "Gone", body: "g\n" } } },
          ],
        },
      });
      scriptFolderWrites(harness);
      expect((await harness.folder.pull()).ok).toBe(true);
      // An unreadable list of folders holds the missing file rather than send its delete.
      const registry = readFileSync(harness.registry);
      writeFileSync(harness.registry, "");
      rmSync(join(harness.dir, "Gone.md"));
      expect((await harness.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await harness.folder.push();
      expect(held.ok && held.value.scan.unsure.map((f) => f.path)).toEqual([
        "Gone.md",
      ]);

      const keeping = withFault(fault, () =>
        harness!.folder.keepHeld(["Gone.md"], { writeBack: true }),
      );
      if (fault === "put-back-pull-crash") {
        await expect(keeping).rejects.toThrow(/could not be run/);
      } else {
        expect((await keeping).ok).toBe(false);
      }
      writeFileSync(harness.registry, registry);
      expect((await harness.folder.push()).ok).toBe(true);
      await pastTheGrace();
      expect((await harness.folder.push()).ok).toBe(true);
      expect(
        deletes(harness),
        "a file kept to be written back was sent to the bin",
      ).toEqual([]);

      expect((await harness.folder.pull()).ok).toBe(true);
      expect(read(harness, "Gone.md")).toContain(id);
    },
  );

  it("lets go of a held file a stopped keep did not write back once its item goes to the bin", async () => {
    const id = "01a00000-0000-7000-8000-0000000005f1";
    harness = await folderHarness("folder-held-write-back-released", {
      items: {
        "core.note": [
          { item: { id, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const registry = readFileSync(harness.registry);
    writeFileSync(harness.registry, "");
    rmSync(join(harness.dir, "Gone.md"));
    expect((await harness.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const held = await harness.folder.push();
    expect(held.ok && held.value.scan.unsure.map((f) => f.path)).toEqual([
      "Gone.md",
    ]);
    await expect(
      withFault("put-back-pull-crash", () =>
        harness!.folder.keepHeld(["Gone.md"], { writeBack: true }),
      ),
    ).rejects.toThrow(/could not be run/);
    writeFileSync(harness.registry, registry);

    expect((await harness.folder.device().deleteItem(id)).ok).toBe(true);
    expect((await harness.folder.pull()).ok).toBe(true);
    const released = await harness.folder.status();
    expect(
      released.ok && released.value.files.map((file) => file.path),
      "the binding of a file whose item went to the bin was kept",
    ).not.toContain("Gone.md");
    expect(existsSync(join(harness.dir, "Gone.md"))).toBe(false);
  });

  it("counts as put back only the files a restore wrote, and keeps the item of one it could not", async () => {
    const files = [0, 1, 2, 3, 4, 5].map((n) =>
      Buffer.from(`the bytes of file ${String(n)}\n`),
    );
    const name = (n: number) => `file-${String(n)}.txt`;
    harness = await folderHarness("folder-removal-restore-unfetched", {
      settings: {
        query: { types: ["core.file"] },
        defaults: { type: "core.file" },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      items: {
        "core.file": files.map((bytes, n) => ({
          item: {
            id: `01a00000-0000-7000-8000-0000000005${String(n).padStart(2, "0")}`,
            type: "core.file",
            properties: {
              title: name(n),
              blob_ref: hashOf(bytes),
              mime_type: "text/plain",
            },
          },
        })),
      },
    });
    scriptFolderWrites(harness);
    let refused = false;
    const [lost, ...served] = files;
    const lostHash = hashOf(lost!);
    const lostHex = lostHash.slice("sha256:".length);
    const server = harness.server;
    server.copyAnswer("GET", `/blobs/${lostHash}/url`, () =>
      refused
        ? refusal(404, "blob_not_found", "Blob not found")
        : writeAnswers.link(`${server.url}/links/${lostHex}`),
    );
    server.copyAnswer("GET", `/links/${lostHex}`, () =>
      refused
        ? refusal(404, "blob_not_found", "Blob not found")
        : { kind: "bytes", status: 200, body: lost! },
    );
    for (const bytes of served) scriptBlob(server, bytes);
    const pulled = await harness.folder.pull();
    expect(pulled.ok && pulled.value.written).toBe(6);

    for (const n of [0, 1, 2]) rmSync(join(harness.dir, name(n)));
    refused = true;
    const paused = await harness.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(3);
    const restored = await harness.folder.restore();
    expect(restored.ok, JSON.stringify(restored)).toBe(true);
    if (!restored.ok) return;
    // The witness: the other two files came back.
    expect(existsSync(join(harness.dir, name(1)))).toBe(true);
    expect(existsSync(join(harness.dir, name(2)))).toBe(true);
    expect(existsSync(join(harness.dir, name(0)))).toBe(false);
    expect(
      restored.value.put_back,
      "a file the restore could not write was counted as written back",
    ).toBe(2);
    expect(restored.value.not_written_back.map((file) => file.path)).toEqual([
      name(0),
    ]);

    await pastTheGrace();
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      deletes(harness),
      "the item of a file the restore could not write was sent to the bin",
    ).toEqual([]);

    refused = false;
    const again = await harness.folder.pull();
    expect(again.ok).toBe(true);
    expect(readFileSync(join(harness.dir, name(0)))).toEqual(lost);
  });

  it("reads the directory first, so a file that is back keeps its item, and writes back only the rest", async () => {
    harness = await folderHarness("folder-removal-restore-reads", {
      items: { "core.note": [0, 1, 2, 3, 4, 5].map(noteRow) },
      settings: tight,
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const shown = [0, 1, 2].map((n) => read(harness!, `Note ${String(n)}.md`));
    for (let n = 0; n < 4; n += 1) {
      rmSync(join(harness.dir, `Note ${String(n)}.md`));
    }
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(4);
    put(harness, "Note 0.md", `${shown[0]!}edited\n`);
    put(harness, "Renamed.md", shown[1]!);
    put(harness, "Note 2.md", "---\ntitle: Something else\n---\nmine\n");
    const restored = await harness.folder.restore();
    expect(
      restored.ok && restored.value,
      JSON.stringify(restored),
    ).toMatchObject({ put_back: 1, not_written_back: [] });
    expect(readdirSync(harness.dir).filter((n) => n.endsWith(".md"))).toEqual([
      "Note 0.md",
      "Note 2.md",
      "Note 3.md",
      "Note 4.md",
      "Note 5.md",
      "Renamed.md",
    ]);
    expect(read(harness, "Note 2.md")).toContain("mine");
    expect((await harness.folder.push()).ok).toBe(true);
    const status = await harness.folder.status();
    const items = new Map(
      status.ok ? status.value.files.map((f) => [f.path, f.item_id]) : [],
    );
    expect(
      ["Note 0.md", "Renamed.md", "Note 2.md"].map((path) => items.get(path)),
      "a file that is back lost its item",
    ).toEqual([0, 1, 2].map((n) => noteRow(n).item.id));
    expect(sentCreates(harness)).toEqual([]);
    expect(deletes(harness)).toEqual([]);
  });

  it("leaves every missing file paused while part of the directory cannot be read, and restores once it can", async () => {
    harness = await folderHarness("folder-removal-restore-unread", {
      items: { "core.note": [0, 1, 2, 3, 4, 5].map(noteRow) },
      settings: tight,
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const names = [0, 1, 2, 3].map((n) => `Note ${String(n)}.md`);
    const shown = read(harness, names[0]!);
    for (const name of names) rmSync(join(harness.dir, name));
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(4);
    put(harness, "sub/Back.md", `${shown}edited\n`);
    chmodSync(join(harness.dir, "sub"), 0o000);
    try {
      const restored = await harness.folder.restore();
      expect(restored.ok, JSON.stringify(restored)).toBe(true);
      if (!restored.ok) return;
      expect(restored.value.put_back).toBe(0);
      expect(restored.value.unsure.map((file) => file.path)).toEqual(names);
      for (const { reason } of restored.value.unsure)
        expect(reason).toContain("`sub` could not be read");
      const status = await harness.folder.status();
      expect(status.ok && status.value.paused.disk).toBe(4);
    } finally {
      chmodSync(join(harness.dir, "sub"), 0o755);
    }
    expect(await harness.folder.restore()).toMatchObject({
      ok: true,
      value: { put_back: 3, unsure: [] },
    });
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentCreates(harness),
      "a file back in the unread part became a second item",
    ).toEqual([]);
    expect(deletes(harness)).toEqual([]);
  });

  it("does not count as put back a file something else stands in for", async () => {
    harness = await folderHarness("folder-removal-restore-foreign", {
      items: { "core.note": [0, 1, 2, 3, 4, 5].map(noteRow) },
      settings: tight,
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    for (let n = 0; n < 3; n += 1) {
      rmSync(join(harness.dir, `Note ${String(n)}.md`));
    }
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(3);
    mkdirSync(join(harness.dir, "Note 0.md"));
    const restored = await harness.folder.restore();
    expect(restored.ok, JSON.stringify(restored)).toBe(true);
    if (!restored.ok) return;
    // The witness: the two other files came back.
    for (const n of [1, 2]) {
      expect(existsSync(join(harness.dir, `Note ${String(n)}.md`))).toBe(true);
    }
    expect(
      restored.value.put_back,
      "a file the restore did not write was counted as put back",
    ).toBe(2);
    expect(
      restored.value.not_written_back.map((file) => [file.path, file.flag]),
    ).toEqual([["Note 0.md", "unwritten"]]);
  });

  it("pauses a large removal from another device", async () => {
    const rows = [0, 1, 2, 3, 4, 5].map(noteRow);
    const trashed = rows
      .slice(0, 3)
      .map((row, at) =>
        copyItemEvent(
          String(at + 2),
          "item.trashed",
          wireItem({ ...row.item, state: "trashed" }),
        ),
      );
    const departing = (label: string, settings?: Record<string, unknown>) =>
      folderHarness(label, {
        items: { "core.note": rows },
        events: [copyReplay("4", trashed)],
        ...(settings ? { settings } : {}),
      });
    // The witness: at the default threshold the three files are taken away.
    const plain = await departing("folder-removal-pull-plain");
    scriptFolderWrites(plain);
    expect((await plain.folder.pull()).ok).toBe(true);
    expect((await plain.folder.device().catchUp()).ok).toBe(true);
    const taken = await plain.folder.pull();
    expect(taken.ok && taken.value.removed).toBe(3);
    await plain.stop();

    harness = await departing("folder-removal-pull", tight);
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const held = await harness.folder.pull();
    expect(held.ok && [held.value.removed, held.value.paused]).toEqual([0, 3]);
    expect(
      readdirSync(harness.dir).filter((name) => name.endsWith(".md")),
    ).toHaveLength(6);
    const status = await harness.folder.status();
    expect(status.ok && status.value.paused).toEqual({
      disk: 0,
      pull: 3,
      additions: 0,
      outside_query: 0,
    });
  });

  it("lets a paused file whose item left by state go when the removal is put back, rather than journaling it again", async () => {
    const rows = [0, 1, 2, 3, 4, 5].map(noteRow);
    harness = await folderHarness("folder-removal-restore-departed", {
      items: { "core.note": rows },
      events: [
        copyReplay("2", [
          copyItemEvent(
            "2",
            "item.state_changed",
            wireItem({ ...rows[0]!.item, state: "archived" }),
          ),
        ]),
      ],
      settings: { ...tight, query: { ...tight.query, state: ["active"] } },
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    for (let n = 0; n < 3; n += 1) {
      rmSync(join(harness.dir, `Note ${String(n)}.md`));
    }
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(3);
    const caught = await harness.folder.device().catchUp();
    expect(caught.ok ? caught.value.applied : 0).toBe(1);
    const restored = await harness.folder.restore();
    expect(restored.ok, JSON.stringify(restored)).toBe(true);
    if (!restored.ok) return;
    // The witness: the two the query still holds are written back.
    for (const n of [1, 2]) {
      expect(existsSync(join(harness.dir, `Note ${String(n)}.md`))).toBe(true);
    }
    expect(
      restored.value.put_back,
      "restore counted as put back a file no pull will write, since the query no longer holds its item's state",
    ).toBe(2);
    expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
    const placing = await harness.folder.device().queue();
    expect(
      placing.ok &&
        placing.value
          .filter((row) => row.kind === "delete_edge")
          .map((row) => row.item_id),
      "restore let a file go without ending its item's placement",
    ).toEqual([rows[0]!.item.id]);

    await pastTheGrace();
    const later = await harness.folder.scan();
    expect(later.ok).toBe(true);
    if (!later.ok) return;
    expect(
      [later.value.missing, later.value.paused, later.value.deleted],
      "the file restore put back was journaled again at the next scan",
    ).toEqual([0, 0, 0]);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((row) => row.kind === "delete_item"),
    ).toEqual([]);
  });

  it("warns of a text near the limit", async () => {
    const largeType = "user.large_text";
    harness = await folderHarness("folder-size", {
      settings: {
        query: { types: ["core.note", largeType] },
        defaults: { type: largeType },
      },
      catalog: typeCatalog([
        wireType(largeType, {
          bodyField: "body",
          fields: {
            title: { type: "string" },
            body: { type: "string", required: true, max_length: 1_000_000 },
          },
        }),
      ]),
    });
    scriptFolderWrites(harness);
    put(harness, "small.md", "---\ntitle: Small\n---\nbody\n");
    put(
      harness,
      "large.md",
      `---\ntitle: Large\n---\n${"x".repeat(960_000)}\n`,
    );
    put(
      harness,
      "default.md",
      `---\ntype: core.note\ntitle: Default\n---\n${"x".repeat(1_000_001)}\n`,
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok).toBe(true);
    if (!scanned.ok) return;
    expect(scanned.value.created).toBe(2);
    expect(scanned.value.flagged.map((file) => file.path)).toEqual([
      "default.md",
    ]);
    expect(scanned.value.flagged[0]?.reason).toContain("body");
    expect(scanned.value.flagged[0]?.reason).toContain("1000000");
    expect(
      scanned.value.warnings.map((file) => [file.path, file.flag]),
      "a text near the server's limit went without a warning, or a small one was warned of",
    ).toEqual([["large.md", "size"]]);
    const status = await harness.folder.status();
    expect(status.ok).toBe(true);
    if (!status.ok) return;
    const warned = (path: string) =>
      status.value.files.find((file) => file.path === path)?.warning;
    expect(
      warned("large.md"),
      "the status did not name the text near the limit",
    ).toMatch(/\d/);
    expect(warned("large.md")).toContain(
      "past that a server on its default size does not take it",
    );
    expect(warned("small.md")).toBeUndefined();
    put(
      harness,
      "later.md",
      `---\ntitle: Later\n---\n${"y".repeat(960_000)}\n`,
    );
    const said = await harness.folder.pushText();
    expect(
      said.ok && said.value,
      "a push did not say the warning in words",
    ).toMatch(/later\.md: .*\d/);
  });

  it("reports each file's status", async () => {
    harness = await folderHarness("folder-status");
    scriptFolderWrites(harness);
    put(harness, "steady.md", "---\ntitle: Steady\n---\nbody\n");
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "queued.md", "---\ntitle: Queued\n---\nbody\n");
    put(harness, "broken.md", "---\ntitle: [unclosed\n---\nbody\n");
    put(harness, "bogus.md", "---\ntitle: Bogus\ntier: bogus\n---\nbody\n");
    put(
      harness,
      "unknown.md",
      "---\ntitle: U\ntype: example.unknown\n---\nx\n",
    );
    put(harness, "system.md", "---\ntitle: S\ntype: system.folder\n---\nx\n");
    put(harness, "filetype.md", "---\ntitle: F\ntype: core.file\n---\nx\n");
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    const status = await harness.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    const of = (path: string) =>
      status.value.files.find((file) => file.path === path);
    expect(of("steady.md")?.status).toBe("in_step");
    expect(of("queued.md")?.status).toBe("waiting");
    expect(of("queued.md")?.waits).toContain("create");
    expect([of("broken.md")?.status, of("broken.md")?.flag]).toEqual([
      "held",
      "unreadable",
    ]);
    expect([of("bogus.md")?.status, of("bogus.md")?.flag]).toEqual([
      "held",
      "unreadable",
    ]);
    for (const path of ["unknown.md", "system.md", "filetype.md"]) {
      expect(
        [of(path)?.status, of(path)?.flag],
        `${path} was not said to be held`,
      ).toEqual(["held", "refused"]);
      expect(of(path)?.waits ?? []).toEqual([]);
    }
    expect(of("unknown.md")?.reason).toContain(
      "example.unknown is not a type this copy holds",
    );
    expect(of("system.md")?.reason).toContain("never as a document");
    expect(of("filetype.md")?.reason).toContain("is a file type");
    expect(
      scanned.ok &&
        scanned.value.flagged
          .filter((file) => file.flag === "refused")
          .map((file) => [file.path, file.reason])
          .sort(),
    ).toEqual(
      ["filetype.md", "system.md", "unknown.md"].map((path) => [
        path,
        of(path)?.reason,
      ]),
    );
    expect(status.value.paused).toEqual({
      disk: 0,
      pull: 0,
      additions: 0,
      outside_query: 0,
    });
  });
});

describe("reading only what changed", () => {
  const idOf = (h: FolderHarness, name: string) =>
    /^marfa_id: "?([^"\n]+)"?$/m.exec(read(h, name))?.[1] ?? "";

  async function editedUnderWatch(label: string): Promise<FolderHarness> {
    const made = await folderHarness(label);
    scriptFolderWrites(made);
    put(made, "kept.md", "---\ntitle: Kept\n---\nfirst\n");
    put(made, "edited.md", "---\ntitle: Edited\n---\nfirst\n");
    expect((await made.folder.push()).ok).toBe(true);
    const updates = sentUpdates(made).length;
    const watching = made.folder.watch();
    try {
      // The watch's first pass reads every file, so it must have ended before the edits.
      await laterPasses(made);
      await pastSilentTurns(3_000);
      const kept = join(made.dir, "kept.md");
      // Staged outside the folder with the file's own time, and copied in by one `cp -p`, which writes in place and puts the time back at once: a pass between a write and a separate `touch` would see the time moved and read the file.
      const staged = join(tempFolder("marfa-time-"), "kept.md");
      writeFileSync(staged, read(made, "kept.md").replace("first", "FIRST"));
      chmodSync(staged, statSync(kept).mode);
      execFileSync("touch", ["-r", kept, staged]);
      execFileSync("cp", ["-p", staged, kept]);
      put(made, "edited.md", read(made, "edited.md").replace("first", "FIRST"));
      await vi.waitFor(
        () => expect(sentUpdates(made).length).toBeGreaterThan(updates),
        { timeout: 20_000, interval: 100 },
      );
      await pastSilentTurns(3_000);
    } finally {
      await watching.stop();
    }
    return made;
  }

  it("does not reread an unchanged file", async () => {
    harness = await editedUnderWatch("folder-quick-pass");
    const sent = sentUpdates(harness).map((update) => update.id);
    // The witness: the edit whose time moved was read and sent.
    expect(sent).toContain(idOf(harness, "edited.md"));
    expect(
      sent,
      "a watch reread a file whose size and time had not changed",
    ).not.toContain(idOf(harness, "kept.md"));
  });

  it("finds a missed change on its full pass", async () => {
    harness = await editedUnderWatch("folder-full-pass");
    const kept = idOf(harness, "kept.md");
    expect(sentUpdates(harness).map((update) => update.id)).not.toContain(kept);
    expect((await harness.folder.push()).ok).toBe(true);
    const sent = sentUpdates(harness).filter((update) => update.id === kept);
    expect(
      sent,
      "a full pass missed a change that left the size and time as they were",
    ).toHaveLength(1);
    expect(JSON.stringify(sent[0]?.body)).toContain("FIRST");
  });

  it("tells a copy from its unread original on a quick pass", async () => {
    harness = await folderHarness("folder-quick-copy");
    scriptFolderWrites(harness);
    put(harness, "note.md", "---\ntitle: Note\n---\nthe original\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = idOf(harness, "note.md");
    const watching = harness.folder.watch();
    try {
      await pastSilentTurns(3_000);
      writeFileSync(join(harness.dir, "copy.md"), read(harness, "note.md"));
      await vi.waitFor(() => expect(sentCreates(harness!)).toHaveLength(2), {
        timeout: 20_000,
        interval: 100,
      });
      await pastSilentTurns(3_000);
    } finally {
      await watching.stop();
    }
    const copy = String(sentCreates(harness)[1]?.id);
    expect(
      copy,
      "the copy took the original's item while the original went unread",
    ).not.toBe(id);
    expect(idOf(harness, "copy.md")).toBe(copy);
    expect(idOf(harness, "note.md")).toBe(id);
    expect(sentUpdates(harness)).toEqual([]);
  });
});

describe("a file's permission", () => {
  const runs = (h: FolderHarness, name: string) =>
    (statSync(join(h.dir, name)).mode & 0o100) !== 0;

  it("keeps a file's executable permission", async () => {
    harness = await folderHarness("folder-executable-push", {
      settings: { query: { types: ["core.note", "core.file"] } },
    });
    scriptFolderWrites(harness);
    acceptUploads(harness.server);
    writeFileSync(join(harness.dir, "run.sh"), "#!/bin/sh\necho run\n");
    chmodSync(join(harness.dir, "run.sh"), 0o755);
    writeFileSync(join(harness.dir, "data.bin"), Buffer.from([1, 2, 3]));
    chmodSync(join(harness.dir, "data.bin"), 0o644);
    expect((await harness.folder.push()).ok).toBe(true);
    const created = (title: string) =>
      sentCreates(harness!).find(
        (create) =>
          (create.properties as Record<string, unknown>).title === title,
      );
    expect(
      (created("run.sh")?.properties as Record<string, unknown>).executable,
      "a file its owner may run went without its permission",
    ).toBe(true);
    // The witness: a file its owner may not run carries no property.
    expect(created("data.bin")?.properties).not.toHaveProperty("executable");

    const watching = harness.folder.watch();
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      await laterPasses(harness);
      chmodSync(join(harness.dir, "run.sh"), 0o644);
      chmodSync(join(harness.dir, "data.bin"), 0o755);
      await vi.waitFor(() => expect(sentUpdates(harness!)).toHaveLength(2), {
        timeout: 20_000,
        interval: 100,
      });
    } finally {
      await watching.stop();
    }
    const sent = Object.fromEntries(
      sentUpdates(harness).map((update) => [
        update.id,
        (update.body.properties as Record<string, unknown>).executable,
      ]),
    );
    expect(sent).toEqual({
      [String(created("run.sh")?.id)]: false,
      [String(created("data.bin")?.id)]: true,
    });
    expect(sentUpdates(harness)).toHaveLength(2);
  });

  it("gives a pulled file the permission its item holds", async () => {
    const tool = "01a00000-0000-7000-8000-00000000f501";
    const plain = "01a00000-0000-7000-8000-00000000f502";
    const later = "01a00000-0000-7000-8000-00000000f503";
    const fileItem = (
      id: string,
      title: string,
      bytes: Buffer,
      extra: Record<string, unknown> = {},
    ) => ({
      id,
      version: 1,
      type: "core.file",
      properties: {
        title,
        blob_ref: hashOf(bytes),
        mime_type: "application/octet-stream",
        ...extra,
      },
    });
    const [toolBytes, plainBytes, laterBytes] = [1, 2, 3].map((n) =>
      Buffer.from([n, n, n]),
    );
    harness = await folderHarness("folder-executable-pull", {
      settings: { query: { types: ["core.file"] } },
      items: {
        "core.file": [
          { item: fileItem(tool, "tool.bin", toolBytes, { executable: true }) },
          { item: fileItem(plain, "plain.bin", plainBytes) },
          { item: fileItem(later, "later.bin", laterBytes) },
        ],
      },
      events: [
        copyLiveReplay("3", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              ...fileItem(later, "later.bin", laterBytes, { executable: true }),
              version: 2,
            }),
          ),
          copyItemEvent(
            "3",
            "item.updated",
            wireItem({
              ...fileItem(tool, "tool.bin", toolBytes, { executable: false }),
              version: 2,
            }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    for (const bytes of [toolBytes, plainBytes, laterBytes]) {
      scriptBlob(harness.server, bytes);
    }
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(runs(harness, "tool.bin"), "a pulled file lost its permission").toBe(
      true,
    );
    // The witness: an item that says nothing is written as not run.
    expect(runs(harness, "plain.bin")).toBe(false);
    expect(runs(harness, "later.bin")).toBe(false);

    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      [runs(harness, "later.bin"), runs(harness, "tool.bin")],
      "a permission changed elsewhere did not reach the file in place",
    ).toEqual([true, false]);
    expect(runs(harness, "plain.bin")).toBe(false);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(sentUpdates(harness)).toEqual([]);

    chmodSync(join(harness.dir, "plain.bin"), 0o755);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(
      runs(harness, "plain.bin"),
      "a pull undid the person's permission",
    ).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(
      sentUpdates(harness).map((update) => [
        update.id,
        (update.body.properties as Record<string, unknown>).executable,
      ]),
    ).toEqual([[plain, true]]);
  });
});

describe("a folder that cannot reach the server", () => {
  it("says once that a watch cannot reach the server, and once that it can again", async () => {
    harness = await folderHarness("folder-watch-reach");
    scriptFolderWrites(harness);
    const watching = harness.folder.watchText();
    const said = (text: string) => watching.stdout.split(text).length - 1;
    try {
      await vi.waitFor(() => expect(watching.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 100,
      });
      await harness.server.offline();
      put(harness, "away.md", "---\ntitle: Away\n---\nwritten offline\n");
      await vi.waitFor(() => expect(said("cannot reach the server")).toBe(1), {
        timeout: 20_000,
        interval: 100,
      });
      put(harness, "later.md", "---\ntitle: Later\n---\nstill offline\n");
      // Passes enough for a line repeated each pass to show.
      await pastSilentTurns(4_000);
      await harness.server.online();
      await vi.waitFor(
        () => {
          expect(said("answers again")).toBe(1);
          expect(sentTitles(harness!).sort()).toEqual(["Away", "Later"]);
        },
        { timeout: 40_000, interval: 100 },
      );
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      await watching.stop();
    }
    expect(
      said("cannot reach the server"),
      `a watch said it could not reach the server more than once while it stayed away: ${watching.stdout}`,
    ).toBe(1);
    expect(watching.stdout).toContain(harness.server.url);
    expect(
      said("answers again"),
      `a watch did not say once that the server was back: ${watching.stdout}`,
    ).toBe(1);
    const offlineLines = watching.stdout
      .split("\n")
      .filter((line) => line.includes("; the server answered 0 change(s)"));
    expect(
      offlineLines.length,
      `a watch printed no pass line while nothing went: ${watching.stdout}`,
    ).toBeGreaterThan(0);
    expect(
      offlineLines.length,
      `a watch printed its line at every pass while nothing went: ${watching.stdout}`,
    ).toBeLessThanOrEqual(2);
    expect(
      offlineLines.every((line) => /waiting/.test(line)),
      `a pass line did not say what waits: ${offlineLines.join("\n")}`,
    ).toBe(true);
  });

  it("waits out a gateway refusing its key, naming no contract, without stopping", async () => {
    const unnamed: Answer = {
      kind: "json",
      status: 401,
      body: { error: { code: "access_denied", message: "at the edge" } },
      contract: null,
    };
    harness = await folderHarness("folder-watch-gateway", {
      events: [unnamed, unnamed, copyLiveReplay("1", [])],
    });
    harness.server.answer("POST", "/items", unnamed);
    scriptFolderWrites(harness);
    put(harness, "gated.md", "---\ntitle: Gated\n---\nbehind a gateway\n");
    const watching = harness.folder.watchText();
    const said = (text: string) => watching.stdout.split(text).length - 1;
    try {
      // Two spells: the watch sends nothing until its stream passes its restore checks (`folder-setup/restored-checked-before-send`), so the gateway refuses the stream first and the write after.
      await vi.waitFor(
        () => {
          expect(said("cannot reach the server")).toBe(2);
          expect(said("answers again")).toBe(2);
          expect(
            harness!.server.requests.filter(
              (request) =>
                request.method === "POST" && request.pathname === "/items",
            ).length,
          ).toBeGreaterThanOrEqual(2);
        },
        { timeout: 40_000, interval: 100 },
      );
      expect(
        watching.running(),
        `a watch stopped on a gateway's 401 as though its key were refused: ${watching.stderr}`,
      ).toBe(true);
    } finally {
      await watching.stop();
    }
    expect(watching.stdout).toMatch(/naming no contract/);
  });

  it("says why a push's drain stopped", async () => {
    harness = await folderHarness("folder-push-stopped");
    harness.server.answer("POST", "/items", answers.unauthorized());
    scriptFolderWrites(harness);
    put(harness, "stopped.md", "---\ntitle: Stopped\n---\nthe key is gone\n");
    const pushed = await harness.folder.pushText();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value,
      `a push whose sending stopped did not say why: ${pushed.value}`,
    ).toMatch(/sending stopped: .*refused the credential/);
    // The witness: the create met the refusal.
    expect(sentTitles(harness)).toEqual(["Stopped"]);
  });

  it("stops a watch whose credential is refused, with the credential's exit", async () => {
    harness = await folderHarness("folder-watch-refused");
    // Before the folder's own doors, so the first create meets it.
    harness.server.answer("POST", "/items", answers.unauthorized());
    scriptFolderWrites(harness);
    put(harness, "refused.md", "---\ntitle: Refused\n---\nthe key is gone\n");
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(
        () =>
          expect(
            watching.running(),
            `a watch went on with a refused credential: ${watching.stdout}`,
          ).toBe(false),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    expect(
      watching.exitCode(),
      `a watch stopped on a refused credential with another exit than a one-off command's: ${watching.stderr}`,
    ).toBe(5);
    expect(watching.stderr).toMatch(/refused this watch's credential/);
    expect(
      watching.stdout,
      `the watch did not say in its own lines why its sending stopped: ${watching.stdout}`,
    ).toMatch(/sending stopped: .*refused the credential/);
    // The witness: it was the create that met the refusal.
    expect(sentTitles(harness)).toEqual(["Refused"]);
  });
});

describe("a folder whose server answers as another instance", () => {
  const other = "11111111-1111-7111-8111-111111111111";

  function envelopeOf(stderr: string): {
    error: { code: string; message: string };
    exit: number;
  } {
    return JSON.parse(refusalLine(stderr)) as {
      error: { code: string; message: string };
      exit: number;
    };
  }

  async function watchedToItsEnd(folder: FolderHarness): Promise<HeldCommand> {
    const watching = folder.folder.watch();
    try {
      await vi.waitFor(
        () =>
          expect(
            watching.running(),
            `a watch went on with another instance at its server: ${watching.stderr}`,
          ).toBe(false),
        { timeout: 20_000, interval: 100 },
      );
    } finally {
      await watching.stop();
    }
    return watching;
  }

  it("ends a watch of one folder whose server answers as another instance with exit 4 and the code instance_changed, as its status does", async () => {
    harness = await folderHarness("folder-watch-instance-changed");
    scriptFolderWrites(harness);
    harness.server.answer("GET", "/", answers.root(Number(BUILT_FOR), other));
    put(harness, "Waits.md", "---\ntitle: Waits\n---\nfor its own instance\n");
    const watching = await watchedToItsEnd(harness);
    expect(watching.exitCode(), watching.stderr).toBe(4);
    const ended = envelopeOf(watching.stderr);
    expect(ended.exit).toBe(4);
    expect(ended.error.code).toBe("instance_changed");
    expect(ended.error.message).toContain(harness.server.url);
    expect(ended.error.message).toContain("another Marfa instance");

    const status = await harness.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(false);
    if (status.ok) return;
    expect(status.refusal.code).toBe("instance_changed");
    expect(envelopeOf(status.refusal.raw).exit).toBe(4);
    expect(status.refusal.raw).toContain(harness.server.url);
  });

  it("says a folder's stop for another instance in its status only until a later watch leaves the folder in step", async () => {
    const edges = new EdgeDoor();
    harness = await folderHarness("folder-status-instance-back", {
      events: [edges.stream()],
    });
    scriptFolderWrites(harness, { edges });
    let instance = other;
    harness.server.answer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance),
    );
    put(harness, "Waits.md", "---\ntitle: Waits\n---\nfor its own instance\n");
    await watchedToItsEnd(harness);
    // The witness: the stop is said while no later pass has run.
    const stopped = await harness.folder.status();
    expect(JSON.stringify(stopped)).toContain("another Marfa instance");

    instance = SCRIPTED_INSTANCE;
    const again = harness.folder.watch();
    const record = join(dirname(harness.registry), "folder-watch.json");
    try {
      await vi.waitFor(
        () => {
          expect(sentTitles(harness!)).toContain("Waits");
          const entry = (
            JSON.parse(readFileSync(record, "utf8")) as {
              processes: Array<{
                pid: number;
                folders: Array<{ last_success_at: string | null }>;
              }>;
            }
          ).processes.find((process) => process.pid === again.pid());
          expect(
            entry?.folders[0]?.last_success_at,
            `${again.stdout}\n${readFileSync(record, "utf8")}`,
          ).toBeTruthy();
        },
        { timeout: 30_000, interval: 100 },
      );
      again.interrupt();
      await again.exited();
    } finally {
      await again.stop();
    }
    const status = await harness.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    expect(
      status.value.watch_stopped ?? null,
      "a status still said the watch stopped the folder after a later watch left it in step",
    ).toBeNull();
  });

  async function stoppedWithChanges(
    name: string,
  ): Promise<{ folder: FolderHarness; count: string }> {
    const folder = await folderHarness(name);
    scriptFolderWrites(folder);
    for (const title of ["Same", "Edited", "Gone", "Before", "Later edit"]) {
      put(folder, `${title}.md`, `---\ntitle: ${title}\n---\nas sent\n`);
    }
    const sent = await folder.folder.push();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    put(folder, "Edited.md", "---\ntitle: Edited\n---\nedited, not sent\n");
    put(folder, "New.md", "---\ntitle: New\n---\nnever sent\n");
    rmSync(join(folder.dir, "Gone.md"));
    renameSync(join(folder.dir, "Before.md"), join(folder.dir, "After.md"));
    const scanned = await folder.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    if (!scanned.ok) throw new Error("the scan failed");
    expect(scanned.value.renamed, "the move was not read as one").toBe(1);
    // The witness: writes wait, so the removal is refused.
    const waiting = await folder.folder.remove();
    expect(waiting.ok, "a folder was removed with a write waiting").toBe(false);
    if (waiting.ok) throw new Error("removed");
    const count = /has (\d+) write\(s\) not yet sent/.exec(
      waiting.refusal.raw,
    )?.[1];
    expect(count, waiting.refusal.raw).toBeDefined();
    expect(existsSync(join(folder.dir, ".marfa", "core.sqlite"))).toBe(true);

    folder.server.answer("GET", "/", answers.root(Number(BUILT_FOR), other));
    const pushed = await folder.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
    if (pushed.ok) throw new Error("pushed");
    expect(pushed.refusal.code).toBe("copy_expired");
    expect(pushed.refusal.raw).toContain("instance_changed");
    put(folder, "Later edit.md", "---\ntitle: Later edit\n---\nedited later\n");
    put(folder, "Later.md", "---\ntitle: Later\n---\nnever scanned\n");
    return { folder, count: count! };
  }

  // A rename gives a note its new name as its title, so After.md is changed as well as moved.
  const unsentFiles = [
    { change: "moved", path: "After.md", from: "Before.md" },
    { change: "changed", path: "After.md" },
    { change: "changed", path: "Edited.md" },
    { change: "deleted", path: "Gone.md" },
    { change: "changed", path: "Later edit.md" },
    { change: "new", path: "Later.md" },
    { change: "new", path: "New.md" },
  ];

  it("removes a folder whose server answers as another instance while writes wait, and answers the folder's ID, how many writes were not sent and each file holding a change by kind", async () => {
    const stopped = await stoppedWithChanges("folder-remove-instance-changed");
    harness = stopped.folder;
    const removed = await harness.folder.remove();
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    const answer = removed.value as {
      removed: boolean;
      folder: string;
      unsent: number;
      files: Array<{
        change: string;
        path?: string | null;
        from?: string | null;
      }>;
    };
    expect(answer.removed).toBe(true);
    expect(answer.folder).toBe(harness.settings.id);
    expect(answer.unsent).toBe(Number(stopped.count));
    expect(
      answer.files.map(({ change, path, from }) => ({
        change,
        path,
        ...(from ? { from } : {}),
      })),
      "Same.md, unchanged since it was sent, is the witness that not every file is named",
    ).toEqual(unsentFiles);
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(false);
    expect(read(harness, "Edited.md")).toContain("edited, not sent");
    expect(existsSync(join(harness.dir, "Gone.md"))).toBe(false);
    expect(sentTitles(harness)).not.toContain("New");
  });

  it("says, removing a folder whose server answers as another instance, how many writes were not sent, each file holding a change by kind, and the folders add command with the directory and folder ID", async () => {
    const stopped = await stoppedWithChanges("folder-remove-instance-said");
    harness = stopped.folder;
    const removed = await harness.folder
      .device()
      .rootText(["folders", "remove", harness.dir]);
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    const said = removed.value;
    expect(said).toContain(
      `${harness.dir} no longer follows the folder ${harness.settings.id}`,
    );
    expect(said).toContain(`${stopped.count} write(s) could not be sent`);
    for (const line of [
      "  moved    After.md, from Before.md",
      "  changed  After.md",
      "  changed  Edited.md",
      "  deleted  Gone.md",
      "  changed  Later edit.md",
      "  new      Later.md",
      "  new      New.md",
    ]) {
      expect(said.split("\n"), said).toContain(line);
    }
    expect(said, "a file unchanged since it was sent was named").not.toContain(
      "Same.md",
    );
    expect(said).toContain(
      `The changes to changed, new and moved files stay in the files in ${harness.dir}`,
    );
    expect(said).toContain(
      `marfa folders add ${harness.dir} --folder ${harness.settings.id}`,
    );
    expect(said).toContain(
      "copy every file of the moved directory but its .marfa folder back into it",
    );
    expect(said).toContain("Delete each deleted file again");
    expect(said).toContain(
      "A file listed as both moved and changed stays at the path it moved to as a conflicted copy, and the folder wrote the item back at its old path",
    );
    expect(said).toContain(
      "Move each file listed only as moved from where the folder wrote it to the path it moved to. Never move a file onto another",
    );
    expect(said).toContain(
      "This keeps a change this folder sent whose delivery the new instance never confirmed",
    );
    expect(said).toContain(
      "a file whose text the new instance never held becomes a conflicted copy to compare with its item: numbered beside the item where the file is at its item's path, and kept at its own path where the file was moved",
    );
    expect(said).toContain(
      `until \`marfa folders status ${harness.dir}\` shows nothing waiting`,
    );
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(false);
  });

  it("refuses to remove a folder whose writes wait once its server answers as its own instance again after another instance answered", async () => {
    harness = await folderHarness("folder-remove-instance-back");
    scriptFolderWrites(harness);
    let instance = other;
    harness.server.answer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), instance),
    );
    put(harness, "Waits.md", "---\ntitle: Waits\n---\nfor its own instance\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
    if (pushed.ok) return;
    expect(pushed.refusal.raw).toContain("instance_changed");

    instance = SCRIPTED_INSTANCE;
    const refused = await harness.folder.remove();
    expect(
      refused.ok,
      "a folder was removed with writes its own instance answers to take",
    ).toBe(false);
    if (refused.ok) return;
    expect(refused.refusal.raw).toContain("not yet sent");
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(true);
    await harness.server.stop();
    const still = await harness.folder.remove();
    expect(still.ok, JSON.stringify(still)).toBe(false);
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(true);
  });

  function removedFiles(
    removed: Awaited<ReturnType<FolderHarness["folder"]["remove"]>>,
  ): Array<{ change: string; path?: string | null; from?: string }> {
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) throw new Error("not removed");
    const answer = removed.value as {
      files: Array<{
        change: string;
        path?: string | null;
        from?: string | null;
      }>;
    };
    return answer.files.map(({ change, path, from }) => ({
      change,
      path,
      ...(from ? { from } : {}),
    }));
  }

  async function stopByAnotherInstance(folder: FolderHarness): Promise<void> {
    folder.server.answer("GET", "/", answers.root(Number(BUILT_FOR), other));
    const pushed = await folder.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
    if (pushed.ok) throw new Error("pushed");
    expect(pushed.refusal.raw).toContain("instance_changed");
  }

  it("names no move its server took, removing a folder whose server answers as another instance, though a later edit to the moved file waits", async () => {
    harness = await folderHarness("folder-remove-instance-move-taken");
    scriptFolderWrites(harness);
    for (const title of ["Old name", "First", "Pending"]) {
      put(harness, `${title}.md`, `---\ntitle: ${title}\n---\nas sent\n`);
    }
    expect((await harness.folder.push()).ok).toBe(true);
    renameSync(
      join(harness.dir, "Old name.md"),
      join(harness.dir, "New name.md"),
    );
    renameSync(join(harness.dir, "First.md"), join(harness.dir, "Second.md"));
    const moved = await harness.folder.push();
    expect(moved.ok && moved.value.scan.renamed, JSON.stringify(moved)).toBe(2);
    put(harness, "Pending.md", "---\ntitle: Pending\n---\nedited, not sent\n");
    put(harness, "Second.md", "---\ntitle: First\n---\nedited, not sent\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    await stopByAnotherInstance(harness);

    expect(removedFiles(await harness.folder.remove())).toEqual([
      { change: "changed", path: "Pending.md" },
      { change: "changed", path: "Second.md" },
    ]);
  });

  it("names a file moved again after its server took its first move, removing a folder whose server answers as another instance, as moved from where the server last held it", async () => {
    harness = await folderHarness("folder-remove-instance-moved-again");
    scriptFolderWrites(harness);
    put(harness, "Third.md", "---\ntitle: Third\n---\nas sent\n");
    expect((await harness.folder.push()).ok).toBe(true);
    renameSync(
      join(harness.dir, "Third.md"),
      join(harness.dir, "Third moved.md"),
    );
    const moved = await harness.folder.push();
    expect(moved.ok && moved.value.scan.renamed, JSON.stringify(moved)).toBe(1);
    put(
      harness,
      "Third moved.md",
      "---\ntitle: Third\n---\nedited, not sent\n",
    );
    expect((await harness.folder.scan()).ok).toBe(true);
    renameSync(
      join(harness.dir, "Third moved.md"),
      join(harness.dir, "Third moved again.md"),
    );
    const again = await harness.folder.scan();
    expect(again.ok && again.value.renamed, JSON.stringify(again)).toBe(1);
    await stopByAnotherInstance(harness);

    // Its edit waits too, so it is named as changed as well as moved.
    expect(removedFiles(await harness.folder.remove())).toEqual([
      { change: "moved", path: "Third moved again.md", from: "Third moved.md" },
      { change: "changed", path: "Third moved again.md" },
    ]);
  });

  it("names, removing a folder whose server answers as another instance, a file made while no write reached the server as new wherever it moved, and none made and deleted", async () => {
    harness = await folderHarness("folder-remove-instance-unsent-new");
    scriptFolderWrites(harness);
    put(harness, "Sent.md", "---\ntitle: Sent\n---\nas sent\n");
    expect((await harness.folder.push()).ok).toBe(true);
    put(harness, "Ghost.md", "---\ntitle: Ghost\n---\nnever sent\n");
    put(harness, "Fresh.md", "---\ntitle: Fresh\n---\nnever sent\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    rmSync(join(harness.dir, "Ghost.md"));
    renameSync(join(harness.dir, "Fresh.md"), join(harness.dir, "Fresher.md"));
    expect((await harness.folder.scan()).ok).toBe(true);
    // A missing file's item goes once the folder's grace for a rename passes.
    await pastTheGrace();
    expect((await harness.folder.scan()).ok).toBe(true);
    await stopByAnotherInstance(harness);

    expect(
      removedFiles(await harness.folder.remove()),
      "Sent.md, unchanged since it was sent, is the witness that not every file is named",
    ).toEqual([{ change: "new", path: "Fresher.md" }]);
  });

  it("removes a folder whose writes wait where its server cannot be asked, after another instance answered there", async () => {
    harness = await folderHarness("folder-remove-instance-unasked");
    scriptFolderWrites(harness);
    harness.server.answer("GET", "/", answers.root(Number(BUILT_FOR), other));
    put(harness, "Waits.md", "---\ntitle: Waits\n---\nfor its own instance\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(false);
    if (pushed.ok) return;
    expect(pushed.refusal.raw).toContain("instance_changed");
    await harness.server.stop();
    const removed = await harness.folder.remove();
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(
      (removed.value as { files: Array<{ path?: string }> }).files.map(
        (file) => file.path,
      ),
    ).toEqual(["Waits.md"]);
    expect(read(harness, "Waits.md")).toContain("for its own instance");
  });

  it("refuses to remove a folder whose writes wait while its server is out of reach", async () => {
    harness = await folderHarness("folder-remove-unreachable");
    scriptFolderWrites(harness);
    put(harness, "Waits.md", "---\ntitle: Waits\n---\nfor a server\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    await harness.server.stop();
    const pushed = await harness.folder.push();
    expect(
      pushed.ok && pushed.value.drain.undelivered,
      JSON.stringify(pushed),
    ).toBe(1);
    const refused = await harness.folder.remove();
    expect(
      refused.ok,
      "a folder was removed with writes its own server may still take",
    ).toBe(false);
    if (refused.ok) return;
    expect(refused.refusal.raw).toContain("not yet sent");
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(true);
  });
});

describe("a watch started straight after a folder is added", () => {
  const id = "01a00000-0000-7000-8000-0000000000c4";

  it("waits for the first hydration instead of ending on a copy without the folder's settings", async () => {
    let release: () => void = () => undefined;
    const slow = new Promise<void>((resolve) => {
      release = resolve;
    });
    harness = await folderHarness("folder-watch-first-hydration", {
      hydrate: false,
      statsHeldUntil: slow,
      items: {
        "core.note": [
          {
            item: {
              id,
              version: 1,
              properties: { title: "first", body: "from the server" },
            },
          },
        ],
      },
    });
    scriptFolderWrites(harness);
    const watching = harness.folder.watch();
    try {
      // Past the watch's first passes, which run while the hydration waits; a watch that ends on one cannot exit while its follow waits on the held read.
      await pastSilentTurns(2_500);
      release();
      await vi.waitFor(
        () =>
          expect(
            existsSync(join(harness!.dir, "first.md")),
            `the folder's first item never became a file: ${watching.stderr}`,
          ).toBe(true),
        { timeout: 20_000, interval: 100 },
      );
      expect(read(harness, "first.md")).toContain("from the server");
      expect(watching.running(), watching.stderr).toBe(true);
    } finally {
      release();
      await watching.stop();
    }
  });
});

describe("a folder's first sync", () => {
  const remoteA = "01a00000-0000-7000-8000-0000000005a1";
  const remoteB = "01a00000-0000-7000-8000-0000000005a2";
  const remote = {
    "core.note": [
      { item: { id: remoteA, properties: { title: "Remote A", body: "a\n" } } },
      { item: { id: remoteB, properties: { title: "Remote B", body: "b\n" } } },
    ],
  };
  const typed = (title: string): string =>
    `---\ntitle: ${title}\n---\nwritten by hand\n`;

  function writesSent(made: FolderHarness): string[] {
    return made.server.requests
      .filter(isContentWrite)
      .map((request) => `${request.method} ${request.pathname}`);
  }

  async function waiting(
    label: string,
    files: Record<string, string> = {},
    items: typeof remote | null = remote,
  ): Promise<FolderHarness> {
    const made = await folderHarness(label, {
      confirm: false,
      hydrate: false,
      files,
      ...(items === null ? {} : { items }),
    });
    scriptFolderWrites(made);
    return made;
  }

  it("says what it will do when the folder is added, and sends and writes nothing", async () => {
    harness = await waiting("first-sync-add", {
      "mine one.md": typed("Mine one"),
      "mine two.md": typed("Mine two"),
      "mine three.md": typed("Mine three"),
    });
    expect(harness.added.first_sync).toEqual({
      waiting: true,
      write: 2,
      send: 3,
      beside: 0,
      left: 0,
      unread: null,
    });
    expect(
      writesSent(harness),
      "a folder waiting for its first sync sent a write",
    ).toEqual([]);
    expect(existsSync(join(harness.dir, "Remote A.md"))).toBe(false);
    expect(read(harness, "mine one.md")).toBe(typed("Mine one"));

    const said = await harness.folder.pushWaiting();
    expect(said.ok && said.value.first_sync).toEqual(harness.added.first_sync);
    expect(writesSent(harness)).toEqual([]);
    const status = await harness.folder.status();
    expect(status.ok && status.value.first_sync).toEqual({
      plan: { write: 2, send: 3, beside: 0, left: 0 },
    });
  });

  it("goes once it is confirmed, and does not ask again", async () => {
    harness = await waiting("first-sync-confirm", {
      "mine.md": typed("Mine"),
    });
    const refused = await harness.folder.pull();
    expect(
      !refused.ok && refused.refusal.raw,
      "a pull wrote into a folder waiting for its first sync",
    ).toContain("first_sync_waiting");
    expect(existsSync(join(harness.dir, "Remote A.md"))).toBe(false);

    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.first_sync).toBe(true);
    // The witness: the same folder, once confirmed, sends and writes.
    const pushed = await harness.folder.push();
    expect(pushed.ok && pushed.value.drain.answered).toBeGreaterThan(0);
    expect(sentTitles(harness)).toEqual(["Mine"]);
    expect(existsSync(join(harness.dir, "Remote A.md"))).toBe(true);
    expect(existsSync(join(harness.dir, "Remote B.md"))).toBe(true);

    const again = await harness.folder.push();
    expect(again.ok && again.value.scan).toBeDefined();
    expect(sentTitles(harness)).toEqual(["Mine"]);
    const status = await harness.folder.status();
    expect(status.ok && status.value.first_sync).toBeUndefined();
    const readded = await harness.folder.add(harness.settings.id, {
      confirm: false,
    });
    expect(readded.ok && readded.value.first_sync.waiting).toBe(false);
  });

  it("refuses a watch while it waits, and a script confirms it with --yes", async () => {
    harness = await waiting("first-sync-watch", { "mine.md": typed("Mine") });
    const watching = harness.folder.watchText();
    try {
      await vi.waitFor(() => expect(watching.running()).toBe(false), {
        timeout: 20_000,
        interval: 100,
      });
    } finally {
      await watching.stop();
    }
    expect(watching.exitCode()).not.toBe(0);
    expect(watching.stderr).toContain("first sync waits for confirmation");
    const coded = harness.folder.watch();
    try {
      await vi.waitFor(() => expect(coded.running()).toBe(false), {
        timeout: 20_000,
        interval: 100,
      });
    } finally {
      await coded.stop();
    }
    expect(coded.exitCode()).toBe(1);
    expect(
      (JSON.parse(coded.stderr) as { error: { code: string } }).error.code,
    ).toBe("first_sync_waiting");
    expect(writesSent(harness)).toEqual([]);
    expect(existsSync(join(harness.dir, "Remote A.md"))).toBe(false);

    second = await folderHarness("first-sync-yes", { items: remote });
    scriptFolderWrites(second);
    expect(second.added.first_sync.waiting).toBe(false);
    const pushed = await second.folder.push();
    expect(pushed.ok).toBe(true);
    expect(existsSync(join(second.dir, "Remote A.md"))).toBe(true);
  });

  it("writes beside a file already where an item's file would go, and says so", async () => {
    harness = await waiting("first-sync-beside", {
      "Remote A.md": typed("Remote A"),
    });
    expect(harness.added.first_sync).toEqual({
      waiting: true,
      write: 2,
      send: 1,
      beside: 1,
      left: 0,
      unread: null,
    });
    expect((await harness.folder.confirm()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    const names = readdirSync(harness.dir).filter((name) =>
      name.startsWith("Remote A"),
    );
    expect(names.sort()).toEqual(["Remote A (2).md", "Remote A.md"]);
    const texts = names.map((name) => read(harness!, name));
    expect(
      texts.filter((text) => text.includes("written by hand")),
      "the person's file was written over or lost",
    ).toHaveLength(1);
    expect(texts.filter((text) => /^a$/m.test(text))).toHaveLength(1);
    expect(sentTitles(harness)).toEqual(["Remote A"]);
    expect(existsSync(join(harness.dir, "Remote B.md"))).toBe(true);
  });

  it("counts a file whose name differs from an item's only in case as a file written beside, not one left", async () => {
    harness = await waiting("first-sync-beside-case", {
      "remote a.md": typed("Remote A"),
    });
    expect(harness.added.first_sync).toEqual({
      waiting: true,
      write: 2,
      send: 1,
      beside: 1,
      left: 0,
      unread: null,
    });
    expect((await harness.folder.confirm()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    const names = readdirSync(harness.dir).filter((name) =>
      name.toLowerCase().startsWith("remote a"),
    );
    expect(
      names,
      "the plan said beside, but the pull wrote otherwise",
    ).toHaveLength(2);
    expect(
      names
        .map((name) => read(harness!, name))
        .filter((text) => text.includes("written by hand")),
      "the person's file was written over or lost",
    ).toHaveLength(1);
  });

  it("counts a file whose name differs from an item's only in Unicode form as a file written beside, not one left", async () => {
    const cafe = "01a00000-0000-7000-8000-0000000005a3";
    harness = await waiting(
      "first-sync-beside-unicode",
      // The same name as the item's title, but decomposed.
      { "Cafe\u0301.md": typed("Cafe\u0301") },
      {
        "core.note": [
          {
            item: { id: cafe, properties: { title: "Caf\u00e9", body: "c\n" } },
          },
        ],
      },
    );
    expect(harness.added.first_sync).toEqual({
      waiting: true,
      write: 1,
      send: 1,
      beside: 1,
      left: 0,
      unread: null,
    });
  });

  it("says it leaves a file it cannot send where an item's file would go, and writes no file there", async () => {
    const broken = "---\ntitle: [unclosed\n---\nthe person's words\n";
    harness = await waiting("first-sync-left", { "Remote A.md": broken });
    expect(harness.added.first_sync).toEqual({
      waiting: true,
      write: 1,
      send: 0,
      beside: 0,
      left: 1,
      unread: null,
    });
    expect((await harness.folder.confirm()).ok).toBe(true);
    expect((await harness.folder.push()).ok).toBe(true);
    expect(read(harness, "Remote A.md")).toBe(broken);
    expect(existsSync(join(harness.dir, "Remote A (2).md"))).toBe(false);
    expect(existsSync(join(harness.dir, "Remote B.md"))).toBe(true);
  });

  it("refuses a drain by the folder's device door while it waits", async () => {
    harness = await waiting("first-sync-drain", { "mine.md": typed("Mine") });
    const drained = await harness.folder.device().drain();
    expect(!drained.ok && drained.refusal.raw).toContain("first_sync_waiting");
    expect(writesSent(harness)).toEqual([]);
    // The witness: confirmed, the same door sends what the scan queued.
    expect((await harness.folder.confirm()).ok).toBe(true);
    const sent = await harness.folder.device().drain();
    expect(sent.ok && sent.value.answered).toBeGreaterThan(0);
  });

  it("confirms itself where there is nothing to write, send or keep", async () => {
    harness = await waiting("first-sync-empty", {}, null);
    expect(harness.added.first_sync).toEqual({
      waiting: false,
      write: null,
      send: null,
      beside: null,
      left: null,
      unread: null,
    });
    const status = await harness.folder.status();
    expect(status.ok && status.value.first_sync).toBeUndefined();
    put(harness, "later.md", typed("Later"));
    const pushed = await harness.folder.push();
    expect(pushed.ok && pushed.value.scan.created).toBe(1);
    expect(sentTitles(harness)).toEqual(["Later"]);
  });

  it("is canceled by removing the folder, which leaves its files", async () => {
    harness = await waiting("first-sync-cancel", { "mine.md": typed("Mine") });
    const queued = await harness.folder.device().queue();
    expect(queued.ok && queued.value.length).toBeGreaterThan(0);
    expect((await harness.folder.remove()).ok).toBe(true);
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(false);
    expect(read(harness, "mine.md")).toBe(typed("Mine"));
    expect(writesSent(harness)).toEqual([]);

    // The witness: once confirmed and queued, the same removal is refused.
    second = await folderHarness("first-sync-cancel-witness");
    scriptFolderWrites(second);
    put(second, "mine.md", typed("Mine"));
    expect((await second.folder.scan()).ok).toBe(true);
    const refused = await second.folder.remove();
    expect(refused.ok).toBe(false);
  });

  it("reads the copy it already holds when the server is out of reach", async () => {
    harness = await waiting("first-sync-offline", { "mine.md": typed("Mine") });
    await harness.server.stop();
    const said = await harness.folder.pushWaiting();
    expect(said.ok && said.value.first_sync).toEqual({
      waiting: true,
      write: 2,
      send: 1,
      beside: 0,
      left: 0,
      unread: null,
    });
    expect(existsSync(join(harness.dir, "Remote A.md"))).toBe(false);
  });

  it("asks of each machine's folder for itself", async () => {
    harness = await waiting("first-sync-machine-one");
    second = await folderHarness("first-sync-machine-two", {
      confirm: false,
      hydrate: false,
      sharing: { server: harness.server, key: KEY },
      folder: harness.settings,
    });
    expect((await harness.folder.confirm()).ok).toBe(true);
    const status = await second.folder.status();
    expect(
      status.ok && status.value.first_sync,
      "one machine's confirmation let another machine's folder go",
    ).toEqual({ plan: { write: 2, send: 0, beside: 0, left: 0 } });
    const first = await harness.folder.status();
    expect(first.ok && first.value.first_sync).toBeUndefined();
  });
});
