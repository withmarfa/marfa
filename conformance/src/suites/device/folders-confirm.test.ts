import { rmSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { pastTheGrace } from "../../utils/core-waits.js";
import { openBindingFolder } from "./binding-folders.shared.js";
import {
  answeredAtTerminal,
  put,
  scriptFolderWrites,
  sentCreates,
} from "./folders.shared.js";
import { folderHarness, type FolderHarness } from "./harness.js";

const made: FolderHarness[] = [];
afterEach(async () => {
  for (const harness of made.splice(0).reverse()) await harness.stop();
});

const settings = {
  query: { types: ["core.note"] },
  defaults: { type: "core.note" },
  removal_threshold: { files: 2, fraction: 0.25 },
  addition_threshold: { files: 2, fraction: 0.25 },
};

const text = (title: string): string => `---\ntitle: ${title}\n---\nbody\n`;

function remove(harness: { dir: string }, from: number, to: number): void {
  for (let n = from; n < to; n += 1)
    rmSync(join(harness.dir, `note-${String(n)}.md`));
}

function drop(harness: FolderHarness, from: number, to: number): void {
  for (let n = from; n < to; n += 1)
    put(harness, `drop-${String(n)}.md`, text(`Drop ${String(n)}`));
}

async function bothPaused(label: string): Promise<FolderHarness> {
  const harness = await folderHarness(label, { settings });
  made.push(harness);
  scriptFolderWrites(harness);
  for (let n = 0; n < 8; n += 1)
    put(harness, `note-${String(n)}.md`, text(`Note ${String(n)}`));
  expect((await harness.folder.push()).ok).toBe(true);
  remove(harness, 0, 3);
  drop(harness, 0, 3);
  expect((await harness.folder.push()).ok).toBe(true);
  await pastTheGrace();
  expect(await paused(harness)).toEqual({ disk: 3, additions: 3 });
  return harness;
}

async function paused(
  harness: FolderHarness,
): Promise<{ disk: number; additions: number }> {
  const status = await harness.folder.status();
  if (!status.ok) throw new Error(status.refusal.raw);
  const { disk, additions } = status.value.paused;
  return { disk, additions };
}

async function digest(
  harness: FolderHarness,
  kind: "removals" | "additions",
): Promise<string> {
  const status = await harness.folder.status();
  if (!status.ok) throw new Error(status.refusal.raw);
  const waits = status.value.to_confirm.find((waits) => waits.kind === kind);
  expect(waits, `status gave no digest for ${kind}`).toBeDefined();
  return waits!.digest;
}

async function sent(
  harness: FolderHarness,
): Promise<{ deleted: number; added: number }> {
  expect((await harness.folder.push()).ok).toBe(true);
  return {
    deleted: harness.server.requests.filter(
      (request) =>
        request.method === "DELETE" && request.pathname.startsWith("/items/"),
    ).length,
    added: sentCreates(harness).length - 8,
  };
}

describe("a folder where a removal and new files both wait", () => {
  it.each([
    ["removals", { deleted: 3, added: 0 }, { disk: 0, additions: 3 }],
    ["additions", { deleted: 0, added: 3 }, { disk: 3, additions: 0 }],
  ] as const)(
    "answers only for the %s it is told to, and leaves the rest paused",
    async (kind, does, left) => {
      const harness = await bothPaused(`confirm-only-${kind}`);
      const said = await harness.folder.pushText();
      const command = `\`folders confirm --${kind}\``;
      expect(said.ok && said.value).toContain(command);
      const confirmed = await harness.folder.confirm({ kind });
      expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
      expect(confirmed.ok && confirmed.value).toMatchObject(does);
      expect(await sent(harness)).toEqual(does);
      expect(await paused(harness)).toEqual(left);
      // Only one kind waits now, so a confirm that names none answers for it.
      expect((await harness.folder.confirm()).ok).toBe(true);
      expect(await sent(harness)).toEqual({ deleted: 3, added: 3 });
    },
  );

  it("is refused in a script that names neither, and answers for both with --yes", async () => {
    const harness = await bothPaused("confirm-both-script");
    const refused = await harness.folder.confirm();
    expect(!refused.ok && refused.refusal.code).toBe("usage");
    for (const flag of ["--removals", "--additions", "--yes"])
      expect(!refused.ok && refused.refusal.raw).toContain(flag);
    expect(await sent(harness)).toEqual({ deleted: 0, added: 0 });
    expect(await paused(harness)).toEqual({ disk: 3, additions: 3 });

    const confirmed = await harness.folder.confirm({ yes: true });
    expect(confirmed.ok && confirmed.value).toMatchObject({
      deleted: 3,
      added: 3,
    });
    expect(await sent(harness)).toEqual({ deleted: 3, added: 3 });
  });

  it.each(["yes", "Y", "no"])(
    "says at a terminal what it would do for each, and obeys %s",
    async (answer) => {
      const harness = await bothPaused(`confirm-both-terminal-${answer}`);
      const { output } = await answeredAtTerminal(
        harness,
        ["confirm"],
        "Confirm both? [y/N]",
        answer,
      );
      expect(output).toContain(
        "3 file(s) are gone from the disk: the item of each goes to the bin, unless its file moved or may have moved to another folder on this computer",
      );
      expect(output).toContain("3 new file(s) become items");
      const does = answer === "no" ? 0 : 3;
      if (answer === "no") expect(output).toContain("nothing was confirmed");
      expect(await sent(harness)).toEqual({ deleted: does, added: does });
    },
  );
});

describe("a confirm that says what the person was shown", () => {
  it.each([
    ["removals", 5],
    ["additions", 4],
  ] as const)(
    "is refused once other files wait among the %s, and changes nothing",
    async (kind, count) => {
      const harness = await bothPaused(`confirm-shown-${kind}`);
      const shown = await digest(harness, kind);
      if (kind === "removals") remove(harness, 3, count);
      else drop(harness, 3, count);
      expect((await harness.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const before = await paused(harness);

      const refused = await harness.folder.confirm({ kind, digest: shown });
      expect(!refused.ok && refused.refusal.local).toBe("pause_changed");
      const now = await digest(harness, kind);
      expect(!refused.ok && refused.refusal.raw).toContain(now);
      expect(await sent(harness)).toEqual({ deleted: 0, added: 0 });
      expect(await paused(harness)).toEqual(before);

      const confirmed = await harness.folder.confirm({ kind, digest: now });
      expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
      expect(await sent(harness)).toEqual(
        kind === "removals"
          ? { deleted: count, added: 0 }
          : { deleted: 0, added: count },
      );
    },
  );

  it.each([
    ["removals", { deleted: 3, added: 0 }, { disk: 0, additions: 3 }],
    ["additions", { deleted: 0, added: 3 }, { disk: 3, additions: 0 }],
  ] as const)(
    "answers for the kind a digest is of when it names none: %s",
    async (kind, does, left) => {
      const harness = await bothPaused(`confirm-digest-alone-${kind}`);
      const stale = await harness.folder.confirm({ digest: "shown" });
      expect(!stale.ok && stale.refusal.local).toBe("pause_changed");
      expect(await paused(harness)).toEqual({ disk: 3, additions: 3 });
      const confirmed = await harness.folder.confirm({
        digest: await digest(harness, kind),
      });
      expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
      expect(await sent(harness)).toEqual(does);
      expect(await paused(harness)).toEqual(left);
    },
  );

  it("takes the kind and the digest from an app", async () => {
    const harness = await bothPaused("confirm-shown-binding");
    const { bound, device } = await openBindingFolder(harness);
    try {
      const status = await bound.status();
      if (!status.ok) throw new Error(status.refusal.raw);
      const [removal, addition] = status.value.toConfirm;
      expect([removal, addition]).toMatchObject([
        { kind: "removals", count: 3, gone: 3, takenAway: 0 },
        { kind: "additions", count: 3, gone: 0, takenAway: 0 },
      ]);
      const { kind, digest } = addition!;
      const refused = await bound.confirm(kind, removal!.digest);
      expect(!refused.ok && refused.refusal.local).toBe("pause_changed");
      const added = await bound.confirm(kind, digest);
      expect(added.ok && added.value).toMatchObject({ deleted: 0, added: 3 });
      const rest = await bound.confirm("every");
      expect(rest.ok && rest.value).toMatchObject({ deleted: 3, added: 0 });
    } finally {
      await device.close();
    }
  });

  it("never answers for a first sync", async () => {
    const harness = await folderHarness("confirm-shown-first-sync", {
      settings,
      confirm: false,
      hydrate: false,
      files: { "mine.md": text("Mine") },
    });
    made.push(harness);
    scriptFolderWrites(harness);
    for (const options of [
      { kind: "additions" },
      { digest: "shown" },
    ] as const) {
      const refused = await harness.folder.confirm(options);
      expect(!refused.ok && refused.refusal.code).toBe("first_sync_waiting");
    }
    // The witness: a confirm that names neither lets the same first sync go.
    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.first_sync).toBe(true);
  });
});
