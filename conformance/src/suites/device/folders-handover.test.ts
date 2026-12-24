import { execFileSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { describe, it, expect, afterEach, vi } from "vitest";
import {
  KEY,
  folderHarness,
  requireBinary,
  scriptFolderItem,
} from "./harness.js";
import type { FolderHarness } from "./harness.js";
import { CliFolder } from "../../device/cli-adapter.js";
import type { HeldCommand, FolderSettings } from "../../device/cli-adapter.js";
import { pastSilentTurns, pastTheGrace } from "../../utils/core-waits.js";
import type { Answer, RecordedRequest } from "../../device/scripted-server.js";
import { put, scriptFolderWrites, sentTitles } from "./folders.shared.js";
import { ownKeychain } from "../../utils/keychain.js";
import { ON_MACOS } from "../../utils/platform.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { withFault } from "../../utils/device-faults.js";

const made: FolderHarness[] = [];
const held: HeldCommand[] = [];
const cleanups: Array<() => void> = [];

afterEach(async () => {
  for (const command of held.splice(0)) {
    // Resumed first, so a suspended process is never left behind stopped.
    try {
      process.kill(command.pid(), "SIGCONT");
    } catch {
      // It has exited.
    }
    await command.stop();
  }
  for (const harness of made.splice(0).reverse()) await harness.stop();
  for (const cleanup of cleanups.splice(0)) cleanup();
});

function unlist(harness: FolderHarness): void {
  const listing = JSON.parse(readFileSync(harness.registry, "utf8")) as {
    folders: Array<{ dir: string }>;
  };
  listing.folders = listing.folders.filter(
    (entry) => entry.dir !== harness.dir,
  );
  writeFileSync(harness.registry, JSON.stringify(listing));
}

function listedDirs(harness: FolderHarness): string[] {
  return (
    JSON.parse(readFileSync(harness.registry, "utf8")) as {
      folders: Array<{ dir: string }>;
    }
  ).folders.map((entry) => entry.dir);
}

async function takenByAnother(
  harness: FolderHarness,
  holder: HeldCommand,
  dir?: string,
): Promise<HeldCommand> {
  const gateDir = tempFolder("marfa-handover-gate-");
  cleanups.push(() => rmSync(gateDir, { recursive: true, force: true }));
  const gate = join(gateDir, "command");
  const scanning = hold(
    harness.folder.hold(["folders", "scan", harness.dir], {
      MARFA_TEST_FAULT: `gate-handed-folder=${gate}`,
    }),
  );
  await vi.waitFor(() => expect(existsSync(`${gate}.ready`)).toBe(true), WAIT);
  await vi.waitFor(
    () => expect(handovers(holder, dir)).toEqual(["let go"]),
    WAIT,
  );
  // A deliberately delayed observer must still find the command holding the folder.
  await pastSilentTurns(2_500);
  expect(scanning.running(), scanning.stderr).toBe(true);
  expect(handovers(holder, dir)).toEqual(["let go"]);
  process.kill(holder.pid(), "SIGSTOP");
  try {
    // SIGSTOP returns before the kernel has necessarily stopped every thread.
    await vi.waitFor(() => {
      const state = execFileSync(
        "ps",
        ["-o", "state=", "-p", String(holder.pid())],
        {
          encoding: "utf8",
        },
      ).trim();
      expect(state).toMatch(/^T/);
    }, WAIT);
    writeFileSync(`${gate}.release`, "");
    await scanning.exited();
    expect(scanning.exitCode(), scanning.stderr).toBe(0);
    const another = hold(harness.folder.watch());
    await vi.waitFor(() => expect(another.stderr).toContain("watching"), WAIT);
    expect(another.running(), another.stdout + another.stderr).toBe(true);
    expect(handovers(holder, dir), holder.stdout).toEqual(["let go"]);
    return another;
  } finally {
    process.kill(holder.pid(), "SIGCONT");
  }
}

const WAIT = { timeout: 30_000, interval: 100 };

// A command creates the file it locks to ask for a folder, so its being there says one has asked.
const requestFile = (harness: FolderHarness): string =>
  join(harness.dir, ".marfa", "core.sqlite.handover-lock");

async function untilAsked(harness: FolderHarness): Promise<void> {
  await vi.waitFor(
    () => expect(existsSync(requestFile(harness))).toBe(true),
    WAIT,
  );
}

function hold(command: HeldCommand): HeldCommand {
  held.push(command);
  return command;
}

function tagged(
  tag: string,
  extra: Partial<FolderSettings> = {},
): FolderSettings {
  return {
    query: { types: ["core.note"], filter: `tags contains "${tag}"` },
    defaults: { tags: [tag] },
    ...extra,
  };
}

async function oneFolder(
  label: string,
  creating?: (answer: Answer, request: RecordedRequest) => Answer,
): Promise<FolderHarness> {
  const harness = await folderHarness(label);
  made.push(harness);
  scriptFolderWrites(harness, { creating });
  return harness;
}

async function twoFolders(label: string): Promise<{
  a: FolderHarness;
  b: FolderHarness;
  idOf: (title: string) => string | undefined;
}> {
  const a = await folderHarness(`${label}-a`, {
    settings: tagged("a", {
      removal_threshold: { files: 2, fraction: 0.25 },
    }),
  });
  made.push(a);
  const otherRow = scriptFolderItem(a.server, tagged("b"));
  const rows = scriptFolderWrites(a);
  const b = await folderHarness(`${label}-b`, {
    sharing: { server: a.server, key: KEY },
    folder: otherRow,
    registry: a.registry,
  });
  made.push(b);
  const idOf = (title: string): string | undefined =>
    [...rows.entries()].find(([, row]) => row.properties.title === title)?.[0];
  return { a, b, idOf };
}

/** A watch of one folder prints each pass's report over several lines, which this passes over. */
function lines(
  watch: HeldCommand,
  dir?: string,
): Array<Record<string, unknown>> {
  return watch.stdout
    .split("\n")
    .slice(0, -1)
    .filter((line) => line.startsWith('{"'))
    .map((line) => JSON.parse(line) as Record<string, unknown>)
    .filter((line) => dir === undefined || line.dir === dir);
}

function handedOver(line: Record<string, unknown>): boolean {
  return line.watching === false && line.code === "handed_over";
}

function takenBack(line: Record<string, unknown>): boolean {
  return line.watching === true && line.taken_back === true;
}

function handovers(watch: HeldCommand, dir?: string): string[] {
  return lines(watch, dir).flatMap((line) =>
    handedOver(line) ? ["let go"] : takenBack(line) ? ["taken back"] : [],
  );
}

function recorded(
  harness: FolderHarness,
  pid: number,
  dir: string,
): { watching: boolean; reason: string | null } | undefined {
  const path = join(dirname(harness.registry), "folder-watch.json");
  if (!existsSync(path)) return undefined;
  const record = JSON.parse(readFileSync(path, "utf8")) as {
    processes: Array<{
      pid: number;
      folders: Array<{ dir: string; watching: boolean; reason: string | null }>;
    }>;
  };
  return record.processes
    .find((process) => process.pid === pid)
    ?.folders.find((folder) => folder.dir === dir);
}

function deletesOf(harness: FolderHarness, id: string): number {
  return harness.server.requests.filter(
    (request) =>
      request.method === "DELETE" && request.pathname === `/items/${id}`,
  ).length;
}

function note(title: string): string {
  return `---\ntitle: ${title}\n---\n${title} body\n`;
}

describe("handing a folder to a command", () => {
  it("hands a folder the watch of every folder holds to folders confirm, keeps the other in step, and takes it back", async () => {
    const { a, b, idOf } = await twoFolders("handover-confirm");
    for (const n of [1, 2, 3, 4])
      put(a, `Note ${String(n)}.md`, note(`Note ${String(n)}`));
    expect((await a.folder.push()).ok).toBe(true);
    const gone = [1, 2, 3].map((n) => idOf(`Note ${String(n)}`) ?? "");
    expect(
      gone.every((id) => id !== ""),
      "a note was not created",
    ).toBe(true);

    const watch = hold(a.folder.watchEvery());
    await vi.waitFor(() => {
      for (const dir of [a.dir, b.dir]) {
        expect(
          lines(watch, dir).some((line) => line.watching === true),
          watch.stdout + watch.stderr,
        ).toBe(true);
      }
    }, WAIT);
    for (const n of [1, 2, 3]) rmSync(join(a.dir, `Note ${String(n)}.md`));
    await vi.waitFor(() => {
      expect(
        lines(watch, a.dir).some(
          (line) =>
            (line.scan as { paused?: number } | undefined)?.paused === 3,
        ),
        watch.stdout,
      ).toBe(true);
    }, WAIT);
    expect(gone.map((id) => deletesOf(a, id))).toEqual([0, 0, 0]);
    // The confirm waits out the rename grace too.
    await pastTheGrace();

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    // The other folder on the Mac could hold them, so the confirm holds them.
    expect(confirmed.value.deleted).toBe(0);
    expect(confirmed.value.unsure.map((file) => file.path).sort()).toEqual([
      "Note 1.md",
      "Note 2.md",
      "Note 3.md",
    ]);
    put(a, "After the confirm.md", note("After the confirm"));
    await vi.waitFor(() => {
      expect(sentTitles(a)).toContain("After the confirm");
      expect(handovers(watch, a.dir), watch.stdout).toEqual([
        "let go",
        "taken back",
      ]);
    }, WAIT);
    expect(gone.map((id) => deletesOf(a, id))).toEqual([0, 0, 0]);
    const said = lines(watch, a.dir).find(handedOver);
    expect(said?.reason, JSON.stringify(said)).toEqual(expect.any(String));

    // A command that holds the folder a while: the other folder is kept in
    // step meanwhile.
    let pushed = false;
    const pushing = withFault("hold-handed-folder=4000", () =>
      a.folder.push(),
    ).then((outcome) => {
      pushed = true;
      return outcome;
    });
    await vi.waitFor(() => {
      expect(handovers(watch, a.dir)).toHaveLength(3);
    }, WAIT);
    await vi.waitFor(() => {
      expect(recorded(a, watch.pid(), a.dir)).toEqual(
        expect.objectContaining({ watching: false, reason: "handed_over" }),
      );
    }, WAIT);
    put(b, "While a is held.md", note("While a is held"));
    await vi.waitFor(() => {
      expect(sentTitles(b)).toContain("While a is held");
    }, WAIT);
    expect(pushed, "the other folder synced only once the command ended").toBe(
      false,
    );
    const outcome = await pushing;
    expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch, a.dir)).toEqual([
        "let go",
        "taken back",
        "let go",
        "taken back",
      ]);
    }, WAIT);
    expect(handovers(watch, b.dir)).toEqual([]);
    await vi.waitFor(() => {
      expect(recorded(a, watch.pid(), a.dir)).toEqual(
        expect.objectContaining({ watching: true, reason: null }),
      );
    }, WAIT);
    expect(watch.running(), watch.stderr).toBe(true);
  });

  it("hands a folder its own watch holds to each command in turn, and the watch ends once the folder is removed", async () => {
    const harness = await oneFolder("handover-one");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    const expected: string[] = [];
    for (const [name, run] of [
      ["pull", () => harness.folder.pull()],
      ["scan", () => harness.folder.scan()],
      ["push", () => harness.folder.push()],
      ["confirm", () => harness.folder.confirm()],
    ] as const) {
      const worked = await run();
      expect(worked.ok, `${name}: ${JSON.stringify(worked)}`).toBe(true);
      // Each command starts once the watch holds the folder again, so each
      // is handed it: let go and taken back once more, never twice in a row.
      expected.push("let go", "taken back");
      await vi.waitFor(() => {
        expect(handovers(watch), `${name}: ${watch.stdout}`).toEqual(expected);
      }, WAIT);
    }
    put(harness, "After.md", note("After"));
    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("After"),
      WAIT,
    );

    const holding = withFault("hold-handed-folder=3000", () =>
      harness.folder.scan(),
    );
    await vi.waitFor(() => {
      expect(recorded(harness, watch.pid(), harness.dir)).toEqual(
        expect.objectContaining({ watching: false, reason: "handed_over" }),
      );
    }, WAIT);
    expect((await holding).ok).toBe(true);
    await vi.waitFor(() => {
      expect(recorded(harness, watch.pid(), harness.dir)).toEqual(
        expect.objectContaining({ watching: true, reason: null }),
      );
    }, WAIT);

    const another = hold(harness.folder.watch());
    await another.exited();
    expect(another.exitCode()).toBe(4);
    expect(another.stderr).toContain("reading_handle");
    expect((await harness.folder.status()).ok).toBe(true);

    const removed = await harness.folder.remove();
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    await watch.exited();
    expect(watch.exitCode(), watch.stderr).toBe(0);
    expect(lines(watch).at(-1)).toEqual({ watching: false, listed: false });
    expect(existsSync(join(harness.dir, ".marfa", "core.sqlite"))).toBe(false);
  });

  it("refuses a command once a suspended watch has not let the folder go in 10 seconds, and both go on once it resumes", async () => {
    const harness = await oneFolder("handover-suspended");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    process.kill(watch.pid(), "SIGSTOP");
    put(harness, "Waiting.md", note("Waiting"));
    const before = await harness.folder.status();
    expect(before.ok).toBe(true);
    const started = Date.now();
    const refused = await harness.folder.scan();
    const waited = Date.now() - started;
    // Read while the watch is still suspended, so only the command could
    // have changed the store.
    const after = await harness.folder.status();
    process.kill(watch.pid(), "SIGCONT");
    expect(
      refused.ok,
      "a command worked a folder a suspended watch holds",
    ).toBe(false);
    if (refused.ok) return;
    expect(refused.refusal.code).toBe("reading_handle");
    expect(refused.refusal.raw).toContain(
      "did not let it go within 10 seconds",
    );
    expect(waited).toBeGreaterThanOrEqual(10_000);
    expect(waited).toBeLessThan(20_000);
    expect(after).toEqual(before);
    expect(handovers(watch)).toEqual([]);

    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("Waiting"),
      WAIT,
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch)).toEqual(["let go", "taken back"]);
    }, WAIT);
  }, 60_000);

  it("goes on syncing a folder whose asking command was killed before the watch let it go", async () => {
    const harness = await oneFolder("handover-killed");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);

    process.kill(watch.pid(), "SIGSTOP");
    expect(existsSync(requestFile(harness))).toBe(false);
    const asking = hold(harness.folder.hold(["folders", "scan", harness.dir]));
    await untilAsked(harness);
    expect(asking.running(), asking.stderr).toBe(true);
    process.kill(asking.pid(), "SIGKILL");
    await asking.exited();
    process.kill(watch.pid(), "SIGCONT");

    put(harness, "After the kill.md", note("After the kill"));
    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("After the kill"),
      WAIT,
    );
    // The watch has looked for a request again by the time it sends a later file.
    put(harness, "Later.md", note("Later"));
    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("Later"),
      WAIT,
    );
    expect(
      handovers(watch),
      "the watch let the folder go to a command that had ended",
    ).toEqual([]);
    // The witness: a command that is there to take it is handed it.
    expect((await harness.folder.scan()).ok).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch)).toEqual(["let go", "taken back"]);
    }, WAIT);
  });

  it.each([
    {
      name: "its own watch, to a command that sends nothing",
      every: false,
      command: "scan",
      waits: [8],
    },
    {
      name: "the watch of every folder, to a push the server names a later wait",
      every: true,
      command: "push",
      waits: [4, 8],
    },
  ] as const)(
    "keeps the server's wait across handing a folder over from $name",
    async ({ every, command, waits }) => {
      // A monotonic clock, so an adjustment of the wall clock cannot move the
      // gaps this measures.
      const attempts: number[] = [];
      const harness = await oneFolder(
        `handover-rate-limit-${command}`,
        (answer) => {
          attempts.push(performance.now());
          const wait = waits[attempts.length - 1];
          return wait === undefined
            ? answer
            : {
                kind: "json",
                status: 429,
                headers: { "retry-after": String(wait) },
                body: {
                  error: { code: "rate_limited", message: "Too many requests" },
                },
              };
        },
      );
      const watch = hold(
        every ? harness.folder.watchEvery() : harness.folder.watch(),
      );
      await vi.waitFor(
        () =>
          expect(
            lines(watch, every ? harness.dir : undefined).some(
              (line) => line.watching === true,
            ) || watch.stderr.includes("watching"),
            watch.stdout + watch.stderr,
          ).toBe(true),
        WAIT,
      );
      put(harness, "One.md", note("One"));
      await vi.waitFor(
        () => expect(attempts, watch.stderr).toHaveLength(1),
        WAIT,
      );
      if (command === "scan") {
        const scanned = await harness.folder.scan();
        expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      } else {
        // The push lets the folder go to wait, and would ask for it again after: it is stopped there, so the watch alone sends next.
        const pushing = hold(
          harness.folder.hold(["folders", "push", harness.dir]),
        );
        await vi.waitFor(
          () => expect(pushing.stderr).toContain("limiting requests; waiting"),
          WAIT,
        );
        await pushing.stop();
      }
      expect(attempts).toHaveLength(waits.length);
      await vi.waitFor(() => {
        expect(handovers(watch, every ? harness.dir : undefined)).toEqual([
          "let go",
          "taken back",
        ]);
      }, WAIT);
      await vi.waitFor(
        () => expect(attempts, watch.stderr).toHaveLength(waits.length + 1),
        { timeout: 60_000, interval: 100 },
      );
      const last = waits.length - 1;
      expect(
        attempts[last + 1]! - attempts[last]!,
        "the watch taken back sent before the wait the server last named",
      ).toBeGreaterThanOrEqual(waits[last]! * 1000 - 100);
      expect(sentTitles(harness)).toEqual(
        Array.from({ length: waits.length + 1 }, () => "One"),
      );
    },
  );

  it("lets a folder go only once the write its pass is sending is answered", async () => {
    let release: () => void = () => undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const harness = await oneFolder(
      "handover-mid-pass",
      (answer: Answer, request) =>
        (JSON.parse(request.body) as { properties?: { title?: string } })
          .properties?.title === "Slow"
          ? { kind: "gated", until: gate, then: answer }
          : answer,
    );
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    put(harness, "Slow.md", note("Slow"));
    await vi.waitFor(() => expect(sentTitles(harness)).toContain("Slow"), WAIT);

    let scannedAt: number | undefined;
    expect(existsSync(requestFile(harness))).toBe(false);
    const scanning = harness.folder.scan().then((outcome) => {
      scannedAt = Date.now();
      return outcome;
    });
    // The watch has been asked, and still waits on the answer.
    await untilAsked(harness);
    await pastSilentTurns(2_500);
    expect(
      scannedAt,
      "the folder was let go while its pass waited on a write's answer",
    ).toBeUndefined();
    const releasedAt = Date.now();
    release();
    const scanned = await scanning;
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    expect(scannedAt).toBeGreaterThanOrEqual(releasedAt);
    // The write went once, and its answer was taken in: the command found
    // nothing to queue for the file.
    expect(
      sentTitles(harness).filter((title) => title === "Slow"),
    ).toHaveLength(1);
    if (scanned.ok) expect(scanned.value.created).toBe(0);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files.find((file) => file.path === "Slow.md")?.status,
    ).toBe("in_step");
    await vi.waitFor(() => {
      expect(handovers(watch)).toEqual(["let go", "taken back"]);
    }, WAIT);
  });

  it("keeps watching a folder named through a linked parent after letting it go", async () => {
    const harness = await oneFolder("handover-linked");
    const links = tempFolder("marfa-handover-link-");
    cleanups.push(() => rmSync(links, { recursive: true, force: true }));
    const parent = join(links, "parent");
    symlinkSync(dirname(harness.dir), parent);
    const linked = new CliFolder(join(parent, "notes"), {
      binary: requireBinary(),
      url: harness.server.url,
      key: KEY,
      registry: harness.registry,
    });
    const watch = hold(linked.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    expect((await harness.folder.scan()).ok).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch), watch.stdout).toEqual(["let go", "taken back"]);
    }, WAIT);
    expect(watch.running(), watch.stdout + watch.stderr).toBe(true);
    put(harness, "Linked.md", note("Linked"));
    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("Linked"),
      WAIT,
    );
  });

  it("hands a folder a watch holds to folders add over it", async () => {
    const harness = await oneFolder("handover-add");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    const added = await harness.folder.add(harness.settings.id);
    expect(added.ok, JSON.stringify(added)).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch), watch.stdout).toEqual(["let go", "taken back"]);
    }, WAIT);
  });

  it("keeps a folder off the list that the command took off it, ending its watch", async () => {
    // Every command lists its folder again as it works, so the list is changed once the command has ended, while the watch is suspended.
    async function letGoAndUnlist(
      harness: FolderHarness,
      watch: HeldCommand,
      dir?: string,
    ): Promise<void> {
      const working = withFault("hold-handed-folder=1500", () =>
        harness.folder.confirm(),
      );
      await vi.waitFor(
        () => expect(handovers(watch, dir)).toEqual(["let go"]),
        WAIT,
      );
      process.kill(watch.pid(), "SIGSTOP");
      expect((await working).ok).toBe(true);
      // The witness: the folder is listed until it is taken off.
      expect(listedDirs(harness)).toContain(harness.dir);
      unlist(harness);
      process.kill(watch.pid(), "SIGCONT");
    }

    const harness = await oneFolder("handover-unlisted");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    await letGoAndUnlist(harness, watch);
    await watch.exited();
    expect(watch.exitCode(), watch.stderr).toBe(0);
    expect(lines(watch).at(-1)).toEqual({ watching: false, listed: false });
    expect(
      listedDirs(harness),
      "the watch listed again a folder the command took off the list",
    ).not.toContain(harness.dir);

    const other = await oneFolder("handover-unlisted-every");
    const every = hold(other.folder.watchEvery());
    await vi.waitFor(() => {
      expect(
        lines(every, other.dir).some((line) => line.watching === true),
      ).toBe(true);
    }, WAIT);
    await letGoAndUnlist(other, every, other.dir);
    await vi.waitFor(() => {
      expect(lines(every, other.dir).at(-1)).toEqual({
        dir: other.dir,
        watching: false,
        listed: false,
      });
    }, WAIT);
    await pastSilentTurns(2_500);
    expect(listedDirs(other)).not.toContain(other.dir);
  });

  it("says a folder it let go is held by another process once that process keeps it", async () => {
    const { a } = await twoFolders("handover-held-every");
    const watch = hold(a.folder.watchEvery());
    await vi.waitFor(() => {
      expect(lines(watch, a.dir).some((line) => line.watching === true)).toBe(
        true,
      );
    }, WAIT);
    const another = await takenByAnother(a, watch, a.dir);
    const heldLines = (): Array<Record<string, unknown>> =>
      lines(watch, a.dir).filter(
        (line) => line.watching === false && line.code === "reading_handle",
      );
    await vi.waitFor(
      () => {
        expect(
          heldLines(),
          JSON.stringify({
            original: watch.stdout,
            anotherOut: another.stdout,
            anotherErr: another.stderr,
            anotherExit: another.exitCode(),
          }),
        ).toHaveLength(1);
        expect(recorded(a, watch.pid(), a.dir)).toEqual(
          expect.objectContaining({
            watching: false,
            reason: "reading_handle",
          }),
        );
      },
      { timeout: 40_000, interval: 200 },
    );
    await pastSilentTurns(6_000);
    expect(heldLines(), "said again unchanged").toHaveLength(1);
    another.interrupt();
    await another.exited();
    await vi.waitFor(() => {
      const said = lines(watch, a.dir);
      const held = said.findIndex(
        (line) => line.watching === false && line.code === "reading_handle",
      );
      expect(
        said.slice(held + 1).some((line) => line.watching === true),
        watch.stdout,
      ).toBe(true);
    }, WAIT);
  }, 90_000);

  it("says a folder its own watch let go is held by another process once that process keeps it", async () => {
    const harness = await oneFolder("handover-held-one");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    const another = await takenByAnother(harness, watch);
    const heldLines = (): Array<Record<string, unknown>> =>
      lines(watch).filter(
        (line) => line.watching === false && line.code === "reading_handle",
      );
    await vi.waitFor(
      () => {
        expect(
          heldLines(),
          JSON.stringify({
            original: watch.stdout,
            anotherOut: another.stdout,
            anotherErr: another.stderr,
            anotherExit: another.exitCode(),
          }),
        ).toHaveLength(1);
      },
      { timeout: 40_000, interval: 200 },
    );
    await pastSilentTurns(3_000);
    expect(heldLines()).toHaveLength(1);
    another.interrupt();
    await another.exited();
    await vi.waitFor(() => {
      expect(lines(watch).at(-1)).toEqual({ watching: true });
    }, WAIT);
    expect(watch.running(), watch.stderr).toBe(true);
  }, 90_000);
});

describe("a folder whose lock file cannot be written", () => {
  function envelope(raw: string): {
    error: { code: string; message: string };
    exit: number;
  } {
    return JSON.parse(raw) as {
      error: { code: string; message: string };
      exit: number;
    };
  }

  it("refuses a command that works the folder, and still reads it", async () => {
    // A superuser writes any file, so no mode would make the lock unwritable.
    expect(process.getuid?.(), "the fixture runs as a superuser").not.toBe(0);
    const harness = await oneFolder("lock-unwritable");
    const lock = join(harness.dir, ".marfa", "core.sqlite.writer-lock");
    expect(existsSync(lock), "the add left no lock file to change").toBe(true);
    put(harness, "Locked.md", note("Locked"));
    chmodSync(lock, 0o400);
    try {
      for (const attempt of ["first", "second"]) {
        const refused = await harness.folder.scan();
        expect(
          refused.ok,
          `${attempt} command: a command worked a folder whose lock file it cannot write`,
        ).toBe(false);
        if (refused.ok) continue;
        const said = envelope(refused.refusal.raw);
        expect(said.error.code, refused.refusal.raw).toBe("store");
        expect(said.error.message, refused.refusal.raw).toContain(
          "core.sqlite.writer-lock",
        );
        expect(said.exit, refused.refusal.raw).toBe(4);
      }
      const read = await harness.folder.status();
      expect(read.ok, JSON.stringify(read)).toBe(true);
    } finally {
      chmodSync(lock, 0o600);
    }
    // The witness: with the lock file writable again, the same command works
    // the folder.
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
  });

  it("refuses a command that asks a watch for the folder once the request file cannot be written", async () => {
    expect(process.getuid?.(), "the fixture runs as a superuser").not.toBe(0);
    const harness = await oneFolder("request-unwritable");
    const request = join(harness.dir, ".marfa", "core.sqlite.handover-lock");
    const watch = hold(harness.folder.watch());
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    // One handover first, which leaves the request file there to change.
    const first = await harness.folder.scan();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch)).toEqual(["let go", "taken back"]);
    }, WAIT);
    expect(existsSync(request), "no handover left a request file").toBe(true);
    chmodSync(request, 0o400);
    try {
      const started = Date.now();
      const refused = await harness.folder.scan();
      const waited = Date.now() - started;
      expect(
        refused.ok,
        "a command worked a folder a watch holds, though it could not ask the watch for it",
      ).toBe(false);
      if (refused.ok) return;
      expect(waited).toBeGreaterThanOrEqual(10_000);
      const said = envelope(refused.refusal.raw);
      expect(said.error.code, refused.refusal.raw).toBe("store");
      expect(said.error.message, refused.refusal.raw).toContain(request);
      expect(said.exit, refused.refusal.raw).toBe(4);
      expect(handovers(watch)).toEqual(["let go", "taken back"]);
    } finally {
      chmodSync(request, 0o600);
    }
    // The witness: with the request file writable again, the watch is asked
    // and lets the folder go.
    const scanned = await harness.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch)).toEqual([
        "let go",
        "taken back",
        "let go",
        "taken back",
      ]);
    }, WAIT);
  }, 60_000);
});

describe("a watch's credential", ON_MACOS, () => {
  it("takes a folder back with the credential it began with, though the keychain cannot be read meanwhile", async () => {
    const harness = await oneFolder("handover-keychain");
    const keychain = ownKeychain("marfa-handover-keychain-");
    cleanups.push(keychain.remove);
    execFileSync("security", [
      "add-generic-password",
      "-A",
      "-s",
      "marfa",
      "-a",
      harness.server.url,
      "-w",
      JSON.stringify({ kind: "key", key: "device-fixture-key-kept" }),
      keychain.path,
    ]);
    const kept = new CliFolder(harness.dir, {
      binary: requireBinary(),
      url: harness.server.url,
      registry: harness.registry,
    });
    const watch = hold(
      kept.hold(["folders", "watch", harness.dir], {
        MARFA_KEYCHAIN: keychain.path,
      }),
    );
    await vi.waitFor(() => expect(watch.stderr).toContain("watching"), WAIT);
    const scanning = withFault("hold-handed-folder=2500", () =>
      harness.folder.scan(),
    );
    await vi.waitFor(() => expect(handovers(watch)).toEqual(["let go"]), WAIT);
    keychain.lock();
    expect((await scanning).ok).toBe(true);
    await vi.waitFor(() => {
      expect(handovers(watch), watch.stdout + watch.stderr).toEqual([
        "let go",
        "taken back",
      ]);
    }, WAIT);
    expect(watch.running(), watch.stderr).toBe(true);
    put(harness, "Kept key.md", note("Kept key"));
    await vi.waitFor(
      () => expect(sentTitles(harness)).toContain("Kept key"),
      WAIT,
    );
  });
});
