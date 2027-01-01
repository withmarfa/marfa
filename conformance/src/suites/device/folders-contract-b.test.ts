import {
  existsSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
  mkdirSync,
  renameSync,
  symlinkSync,
  chmodSync,
  statSync,
  realpathSync,
  cpSync,
} from "node:fs";
import { join } from "node:path";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { CliFolder } from "../../device/cli-adapter.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { keychainEnv } from "../../utils/keychain.js";
import { ON_MACOS } from "../../utils/platform.js";
import {
  detachImage,
  detachImageAtCleanup,
  onCleanup,
  tempFolder,
} from "../../utils/temp-folder.js";
const execute = promisify(execFile);
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FolderDoor } from "../../device/folder-door.js";
import {
  copyItemEvent,
  refusal,
  copyReplay,
  wireItem,
  wireEdge,
  answers,
  typeCatalog,
  wireType,
} from "../../device/marfa-answers.js";
import {
  folderHarness,
  folderItem,
  scriptWrites,
  scriptBlob,
  hashOf,
  KEY,
  requireBinary,
  asStoreBeforeCarriedRecords,
  type FolderHarness,
} from "./harness.js";

import {
  bindingFolderHarness,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import {
  checkedThenCaught,
  EdgeDoor,
  idIn,
  onCaseSensitiveVolume,
  scriptFolderWrites,
} from "./folders.shared.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;
afterEach(async () => {
  await second?.stop();
  second = undefined;
  await harness?.stop();
  harness = undefined;
});
const row = (n: number) => ({
  item: {
    id: `01a00000-0000-7000-8000-0000000004${String(n).padStart(2, "0")}`,
    version: 1,
    properties: { title: `Note ${String(n)}`, body: "body\n", status: "ready" },
  },
});
const tight = {
  query: { types: ["core.note"] },
  removal_threshold: { files: 2, fraction: 0.25 },
};

async function departing(
  label: string,
  state: "trashed" | "archived" = "trashed",
) {
  const rows = Array.from({ length: 6 }, (_, n) => row(n));
  const made = await folderHarness(label, {
    items: { "core.note": rows },
    settings: { ...tight, query: { types: ["core.note"], state: ["active"] } },
    events: [
      copyReplay(
        "4",
        rows
          .slice(0, 3)
          .map((r, n) =>
            copyItemEvent(
              String(n + 2),
              state === "trashed" ? "item.trashed" : "item.state_changed",
              wireItem({ ...r.item, state }),
            ),
          ),
      ),
    ],
  });
  scriptWrites(made.server, {
    edges: [
      refusal(403, "edge_type_not_permitted", "the key cannot place this item"),
    ],
  });
  made.server.copyAnswer(
    "GET",
    /^\/edges\/[^/]+$/,
    refusal(404, "edge_not_found", "the edge is absent"),
  );
  expect((await made.folder.pull()).ok).toBe(true);
  expect((await made.folder.device().catchUp()).ok).toBe(true);
  return made;
}

it("says a pull-side removal waits in push output with both ways to resolve it", async () => {
  harness = await departing("contract-b-pause-text");
  const result = await harness.folder.pushText();
  expect(result.ok, JSON.stringify(result)).toBe(true);
  if (!result.ok) return;
  expect(result.value).toContain(
    "a large removal waits: 3 file(s) left in place whose items left elsewhere",
  );
  expect(result.value).toContain("folders confirm");
  expect(result.value).toContain("folders restore");
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(true);
});

it.each(["trashed", "archived"] as const)(
  "confirms a paused pull removal of %s items",
  async (state) => {
    harness = await departing(`contract-b-confirm-${state}`, state);
    const paused = await harness.folder.pull();
    expect(paused.ok && paused.value.paused).toBe(3);
    expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(true);
    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.removed).toBe(3);
    for (const n of [0, 1, 2])
      expect(existsSync(join(harness.dir, `Note ${String(n)}.md`))).toBe(false);
    expect(existsSync(join(harness.dir, "Note 3.md"))).toBe(true);
  },
);

it("reports a paused pull removal the volume refused, and keeps it paused", async () => {
  harness = await departing("contract-b-confirm-refused");
  const paused = await harness.folder.pull();
  expect(paused.ok && paused.value.paused).toBe(3);
  const refused = await fault("rename-new-unsupported=Note 0.md", () =>
    harness!.folder.confirm(),
  );
  expect(refused.ok, JSON.stringify(refused)).toBe(true);
  if (!refused.ok) return;
  expect(refused.value.removed).toBe(2);
  expect(
    refused.value.refused.map((file) => file.path),
    "a removal the volume refused went unreported",
  ).toEqual(["Note 0.md"]);
  expect(refused.value.refused[0]!.reason).toMatch(
    /rename a file without replacing another/,
  );
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(true);
  const status = await harness.folder.status();
  expect(status.ok && status.value.paused.pull).toBe(1);
  // The witness: where the volume takes it, the same confirmation does.
  const confirmed = await harness.folder.confirm();
  expect(
    confirmed.ok && [confirmed.value.removed, confirmed.value.refused],
  ).toEqual([1, []]);
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
});

it.each(["trashed", "archived"] as const)(
  "restores a paused pull removal of %s items into a held state",
  async (state) => {
    harness = await departing(`contract-b-restore-${state}`, state);
    const paused = await harness.folder.pull();
    expect(paused.ok && paused.value.paused).toBe(3);
    const held = await harness.folder.status();
    expect(
      held.ok &&
        held.value.files
          .filter((f) => /^Note [012]\.md$/.test(f.path))
          .map((f) => f.flag),
    ).toEqual(["removal", "removal", "removal"]);
    const restored = await harness.folder.restore();
    expect(restored.ok && restored.value.restored).toBe(3);
    const queued = await harness.folder.device().queue();
    const transitions =
      queued.ok && queued.value.filter((r) => r.kind === "transition_item");
    expect(transitions).toHaveLength(3);
    for (const n of [0, 1, 2]) {
      expect(transitions).toContainEqual(
        expect.objectContaining({
          item_id: row(n).item.id,
          body: { state: "active", from: state },
        }),
      );
    }
    const status = await harness.folder.status();
    expect(status.ok && status.value.paused).toEqual({
      disk: 0,
      pull: 0,
      additions: 0,
      outside_query: 0,
    });
    for (const n of [0, 1, 2])
      expect(existsSync(join(harness.dir, `Note ${String(n)}.md`))).toBe(true);
  },
);

it("restores both halves of a removal, and a file edited or renamed meanwhile keeps its item", async () => {
  harness = await departing("contract-b-restore-both");
  expect(await harness.folder.pull()).toMatchObject({ value: { paused: 3 } });
  const at = (name: string) => join(harness!.dir, name);
  for (const n of [3, 4, 5]) rmSync(at(`Note ${String(n)}.md`));
  expect(await harness.folder.scan()).toMatchObject({ value: { paused: 3 } });
  const waits = await harness.folder.status();
  expect(waits.ok && waits.value.to_confirm).toMatchObject([
    { kind: "removals", count: 6, gone: 3, taken_away: 3 },
  ]);
  writeFileSync(
    at("Note 0.md"),
    `${readFileSync(at("Note 0.md"), "utf8")}edited\n`,
  );
  renameSync(at("Note 1.md"), at("Renamed.md"));
  expect(await harness.folder.restore()).toMatchObject({
    ok: true,
    value: { restored: 3, put_back: 3 },
  });
  const status = await harness.folder.status();
  const items = new Map(
    status.ok ? status.value.files.map((f) => [f.path, f.item_id]) : [],
  );
  expect([items.get("Note 0.md"), items.get("Renamed.md")]).toEqual([
    row(0).item.id,
    row(1).item.id,
  ]);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok && queued.value.filter((write) => write.kind === "create_item"),
    "a file of a restored item became a new item",
  ).toEqual([]);
});

it("keeps the server's newer state when a queued folder restore reaches it after an archive", async () => {
  harness = await departing("contract-b-stale-bin-restore");
  expect(await harness.folder.pull()).toMatchObject({
    ok: true,
    value: { paused: 3 },
  });
  expect(await harness.folder.restore()).toMatchObject({
    ok: true,
    value: { restored: 3 },
  });
  const device = harness.folder.device();
  for (const n of [0, 1, 2]) {
    const { item } = row(n);
    harness.server.answer(
      "POST",
      `/items/${item.id}/transition`,
      refusal(409, "state_conflict", "The item is archived, not trashed.", {
        expected: "trashed",
        actual: "archived",
      }),
    );
    harness.server.copyAnswer(
      "GET",
      `/items/${item.id}`,
      answers.updated(wireItem({ ...item, state: "archived" })),
    );
  }
  const drained = await device.drain();
  for (const n of [0, 1, 2]) {
    const { id } = row(n).item;
    const sent = harness.server.requests.find(
      (r) => r.method === "POST" && r.pathname === `/items/${id}/transition`,
    );
    expect(JSON.parse(sent?.body ?? "null")).toEqual({
      state: "active",
      from: "trashed",
    });
    expect(
      drained.ok &&
        drained.value.verdicts.find(
          (v) => v.item_id === id && v.kind === "transition_item",
        ),
    ).toMatchObject({
      verdict: "refused",
      reason: "state_conflict",
    });
    expect(await device.get(id)).toMatchObject({
      ok: true,
      value: { state: "archived" },
    });
  }
});

it("does not count a missing unmatched file as put back when restoring a removal", async () => {
  const rows = Array.from({ length: 6 }, (_, n) => row(n));
  harness = await folderHarness("contract-b-restore-filter", {
    items: { "core.note": rows },
    settings: {
      ...tight,
      query: { types: ["core.note"], filter: 'properties.status eq "ready"' },
    },
    events: [
      copyReplay("2", [
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({
            ...rows[0]!.item,
            version: 2,
            properties: { ...rows[0]!.item.properties, status: "done" },
          }),
        ),
      ]),
    ],
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  for (const n of [0, 1, 2]) rmSync(join(harness.dir, `Note ${String(n)}.md`));
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const restored = await harness.folder.restore();
  expect(restored.ok, JSON.stringify(restored)).toBe(true);
  if (!restored.ok) return;
  expect(restored.value.put_back).toBe(2);
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
  for (const n of [1, 2])
    expect(
      readFileSync(join(harness.dir, `Note ${String(n)}.md`), "utf8"),
    ).toContain("body");
  const scanned = await harness.folder.scan();
  expect(scanned.ok && scanned.value.missing).toBe(1);
});

it.each([
  { total: 12, missing: 10, paused: 0 },
  { total: 12, missing: 11, paused: 11 },
  { total: 44, missing: 11, paused: 0 },
  { total: 44, missing: 12, paused: 12 },
])(
  "pauses only past both default removal thresholds ($missing of $total)",
  async ({ total, missing, paused }) => {
    harness = await folderHarness("contract-b-threshold", {
      items: { "core.note": Array.from({ length: total }, (_, n) => row(n)) },
    });
    expect((await harness.folder.pull()).ok).toBe(true);
    for (let n = 0; n < missing; n += 1)
      rmSync(join(harness.dir, `Note ${String(n)}.md`));
    const scanned = await harness.folder.scan();
    expect(scanned.ok && scanned.value.paused).toBe(paused);
    const status = await harness.folder.status();
    expect(status.ok && status.value.paused).toEqual({
      disk: paused,
      pull: 0,
      additions: 0,
      outside_query: 0,
    });
  },
);

/** A look at the folder once the rename grace of the files the last look found missing has passed on the engine's clock, which decides their deletions, and the send of what that queued. The grace is moved past, not waited out. */
async function lookPastTheGrace(made: BindingFolderHarness) {
  await made.device.clock.advance(5_000);
  const scan = await made.bound.testScan();
  if (!scan.ok) throw new Error(JSON.stringify(scan));
  const drain = await made.bound.testDrain();
  if (!drain.ok) throw new Error(JSON.stringify(drain));
  return scan.value;
}

const deletesSent = (made: BindingFolderHarness) =>
  made.server.requests.filter(
    (request) =>
      request.method === "DELETE" && /^\/items\/[^/]+$/.test(request.pathname),
  ).length;

/** 230 bound notes: the three passes of the ceiling fixtures need at least 221. */
const manyNotes = () =>
  Array.from({ length: 230 }, (_, n) => ({
    item: {
      id: `01a00000-0000-7000-8000-0000000${String(n).padStart(5, "0")}`,
      version: 1,
      properties: { title: `Many ${String(n)}`, body: "body\n" },
    },
  }));

it("pauses a pass that removes more than 100 files whatever their share, judging each pass alone", async () => {
  // A fraction of 1 leaves only the ceiling to pause a pass, whatever the
  // share of the folder it removes.
  const made = await bindingFolderHarness("contract-b-ceiling", {
    items: { "core.note": manyNotes() },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { fraction: 1 },
    },
  });
  harness = made;
  scriptFolderWrites(made, { edges: new EdgeDoor() });
  expect((await made.bound.testOpen()).ok).toBe(true);
  expect((await made.bound.testPull()).ok).toBe(true);
  const remove = (from: number, count: number) => {
    for (let n = from; n < from + count; n += 1)
      rmSync(join(made.dir, `Many ${String(n)}.md`));
  };
  // A pass of exactly 100 is not past the ceiling, and a second of 20 is not
  // counted with it, whose deletions were sent: together they are 120.
  let sent = 0;
  for (const count of [100, 20]) {
    remove(sent, count);
    const scanned = await made.bound.testScan();
    expect(scanned.ok && scanned.value.paused).toBe(0);
    const decided = await lookPastTheGrace(made);
    expect(decided.paused).toBe(0);
    sent += count;
    expect(deletesSent(made)).toBe(sent);
  }
  remove(sent, 101);
  const scanned = await made.bound.testScan();
  expect(scanned.ok && scanned.value.paused).toBe(101);
  const decided = await lookPastTheGrace(made);
  expect(decided.paused).toBe(101);
  expect(deletesSent(made), "a removal past the ceiling was sent").toBe(sent);
});

it("pauses a pass past a lowered ceiling though it removes a small share of the folder", async () => {
  // 21 of 230 files is 9%, under both default thresholds, so only the
  // ceiling of 20 can pause it.
  const made = await bindingFolderHarness("contract-b-ceiling-small", {
    items: { "core.note": manyNotes() },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { ceiling: 20 },
    },
  });
  harness = made;
  scriptFolderWrites(made, { edges: new EdgeDoor() });
  expect((await made.bound.testOpen()).ok).toBe(true);
  expect((await made.bound.testPull()).ok).toBe(true);
  for (let n = 0; n < 21; n += 1)
    rmSync(join(made.dir, `Many ${String(n)}.md`));
  const scanned = await made.bound.testScan();
  expect(scanned.ok && scanned.value.paused).toBe(21);
  const decided = await lookPastTheGrace(made);
  expect(decided.paused).toBe(21);
  expect(deletesSent(made), "a removal past the ceiling was sent").toBe(0);
});

it("pauses nothing where two passes each remove files under the default thresholds, though together they pass them", async () => {
  const made = await bindingFolderHarness("contract-b-passes-alone", {
    items: { "core.note": Array.from({ length: 40 }, (_, n) => row(n)) },
  });
  harness = made;
  scriptFolderWrites(made, { edges: new EdgeDoor() });
  expect((await made.bound.testOpen()).ok).toBe(true);
  expect((await made.bound.testPull()).ok).toBe(true);
  const remove = (from: number, count: number) => {
    for (let n = from; n < from + count; n += 1)
      rmSync(join(made.dir, `Note ${String(n)}.md`));
  };
  // Ten files are not more than 10, so neither pass is held, and the second
  // is not added to the first, whose deletions were sent: together they are
  // 20 files and half the folder.
  for (const from of [0, 10]) {
    remove(from, 10);
    const scanned = await made.bound.testScan();
    expect(
      scanned.ok && scanned.value.paused,
      "a pass was held for the files an earlier pass removed",
    ).toBe(0);
    const decided = await lookPastTheGrace(made);
    expect(decided.paused).toBe(0);
    expect(deletesSent(made)).toBe(from + 10);
  }
  // The witness: a pass of 11 of the 20 files left is held, so the two
  // passes above went unheld for being judged alone and not for want of a guard.
  remove(20, 11);
  const scanned = await made.bound.testScan();
  expect(scanned.ok && scanned.value.paused).toBe(11);
  const decided = await lookPastTheGrace(made);
  expect(decided.paused).toBe(11);
  expect(deletesSent(made), "a removal past both thresholds was sent").toBe(20);
});

it("keeps what is left of a paused removal paused while its files are put back in two parts, and ends the pause with the last of them", async () => {
  let raised: Record<string, unknown> = {};
  const made = await bindingFolderHarness("contract-b-pause-stands", {
    items: { "core.note": Array.from({ length: 40 }, (_, n) => row(n)) },
    events: checkedThenCaught(() =>
      copyReplay("2", [copyItemEvent("2", "item.updated", raised)]),
    ),
  });
  harness = made;
  scriptFolderWrites(made, { edges: new EdgeDoor() });
  expect((await made.bound.testOpen()).ok).toBe(true);
  expect((await made.bound.testPull()).ok).toBe(true);
  const away = tempFolder("contract-b-away");
  const move = (from: string, to: string, first: number, end: number) => {
    for (let n = first; n < end; n += 1) {
      const name = `Note ${String(n)}.md`;
      renameSync(join(from, name), join(to, name));
    }
  };
  const looked = async () => {
    expect((await made.bound.testScan()).ok).toBe(true);
    return lookPastTheGrace(made);
  };
  move(made.dir, away, 0, 20);
  expect((await looked()).paused).toBe(20);
  made.settings.settings = {
    query: { types: ["core.note"] },
    removal_threshold: { files: 1000, ceiling: 1000 },
  };
  made.settings.version = 2;
  raised = folderItem(made.settings);
  expect((await made.bound.testCatchUp()).ok).toBe(true);

  move(away, made.dir, 0, 14);
  expect((await looked()).paused, "what was left was let go").toBe(6);
  move(made.dir, away, 30, 32);
  expect((await looked()).paused, "a later deletion did not join").toBe(8);
  expect(deletesSent(made)).toBe(0);

  move(away, made.dir, 14, 20);
  move(away, made.dir, 30, 32);
  const back = await looked();
  expect([back.paused, back.created]).toEqual([0, 0]);
  // The witness: once the pause has ended, as few files go.
  move(made.dir, away, 0, 6);
  expect((await looked()).paused).toBe(0);
  expect(deletesSent(made)).toBe(6);
});

it("judges what a confirm could not decide anew, and holds no later deletion for it", async () => {
  const made = await bindingFolderHarness("contract-b-confirm-left", {
    items: { "core.note": Array.from({ length: 40 }, (_, n) => row(n)) },
  });
  harness = made;
  scriptFolderWrites(made, { edges: new EdgeDoor() });
  expect((await made.bound.testOpen()).ok).toBe(true);
  expect((await made.bound.testPull()).ok).toBe(true);
  const remove = (from: number, end: number) => {
    for (let n = from; n < end; n += 1)
      rmSync(join(made.dir, `Note ${String(n)}.md`));
  };
  remove(0, 20);
  expect((await made.bound.testScan()).ok).toBe(true);
  expect((await lookPastTheGrace(made)).paused).toBe(20);
  remove(20, 23);
  expect((await made.bound.testScan()).ok).toBe(true);
  expect((await made.bound.testClose()).ok).toBe(true);
  const confirmed = await made.bound.confirm();
  expect(
    confirmed.ok && [confirmed.value.deleted, confirmed.value.unsure.length],
    JSON.stringify(confirmed),
  ).toEqual([20, 3]);
  const status = await made.bound.status();
  expect(status.ok && status.value.paused.disk).toBe(3);
  expect((await made.bound.testOpen()).ok).toBe(true);

  remove(30, 31);
  expect((await made.bound.testScan()).ok).toBe(true);
  expect((await lookPastTheGrace(made)).paused).toBe(0);
  expect(deletesSent(made), "a confirmed deletion still waits").toBe(24);
});

it("lets go of a file edited here that a paused pull removal holds, once its edit is sent", async () => {
  const rows = Array.from({ length: 6 }, (_, n) => row(n));
  const changed = (n: number, at: number, state: "active" | "archived") =>
    copyItemEvent(
      String(at),
      "item.state_changed",
      wireItem({ ...rows[n]!.item, version: at, state }),
    );
  harness = await folderHarness("contract-b-pull-pause-edited", {
    items: { "core.note": rows },
    settings: { ...tight, query: { types: ["core.note"], state: ["active"] } },
    events: [
      copyReplay(
        "4",
        [0, 1, 2].map((n) => changed(n, n + 2, "archived")),
      ),
      copyReplay("6", [changed(1, 5, "active"), changed(2, 6, "active")]),
      copyReplay("7", [changed(3, 7, "archived")]),
    ],
  });
  let door: FolderDoor | undefined;
  scriptFolderWrites(harness, {
    door: (made) => {
      door = made;
    },
  });
  const caughtUp = async () => {
    expect((await harness!.folder.device().catchUp()).ok).toBe(true);
    const pulled = await harness!.folder.pull();
    if (!pulled.ok) throw new Error(JSON.stringify(pulled));
    return pulled.value;
  };
  expect((await harness.folder.pull()).ok).toBe(true);
  expect((await caughtUp()).paused).toBe(3);
  const edited = join(harness.dir, "Note 0.md");
  writeFileSync(edited, `${readFileSync(edited, "utf8")}more words\n`);
  expect((await harness.folder.scan()).ok).toBe(true);
  expect((await caughtUp()).paused, "an unsent edit let the file go").toBe(1);

  Object.assign(door!.rows.get(rows[0]!.item.id)!, {
    state: "archived",
    version: 2,
  });
  expect((await harness.folder.device().drain()).ok).toBe(true);
  // Item 3 left too, and nothing waits any more to hold its file.
  const sent = await caughtUp();
  expect([sent.paused, sent.kept, sent.removed]).toEqual([0, 1, 1]);
  expect(existsSync(edited)).toBe(true);
});

it("keeps what is left of a paused pull removal paused while its items come back", async () => {
  const rows = Array.from({ length: 6 }, (_, n) => row(n));
  const changed = (n: number, at: number, state: "active" | "archived") =>
    copyItemEvent(
      String(at),
      "item.state_changed",
      wireItem({ ...rows[n]!.item, version: at, state }),
    );
  harness = await folderHarness("contract-b-pull-pause-stands", {
    items: { "core.note": rows },
    settings: { ...tight, query: { types: ["core.note"], state: ["active"] } },
    events: [
      copyReplay(
        "4",
        [0, 1, 2].map((n) => changed(n, n + 2, "archived")),
      ),
      copyReplay("7", [
        changed(0, 5, "active"),
        changed(1, 6, "active"),
        changed(3, 7, "archived"),
      ]),
    ],
  });
  scriptFolderWrites(harness);
  const caughtUp = async () => {
    expect((await harness!.folder.device().catchUp()).ok).toBe(true);
    return harness!.folder.pull();
  };
  expect((await harness.folder.pull()).ok).toBe(true);
  const paused = await caughtUp();
  expect(paused.ok && paused.value.paused).toBe(3);

  // Item 2 is still away, and item 3 left meanwhile.
  const later = await caughtUp();
  expect(later.ok && [later.value.removed, later.value.paused]).toEqual([0, 2]);
  expect(
    readdirSync(harness.dir).filter((name) => name.endsWith(".md")),
  ).toHaveLength(6);
  const confirmed = await harness.folder.confirm();
  expect(confirmed.ok && confirmed.value.removed).toBe(2);
});

it("reads status from disk and the held copy without contacting the server", async () => {
  harness = await folderHarness("contract-b-status-local", {
    items: { "core.note": [row(0)] },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const before = harness.server.requests.length;
  writeFileSync(join(harness.dir, "unbound.bin"), "unbound bytes");
  const status = await harness.folder.status();
  expect(
    status.ok &&
      status.value.files.find((f) => f.path === "unbound.bin")?.status,
  ).toBe("outside");
  expect(harness.server.requests).toHaveLength(before);
});

it("refuses restore while first sync waits and confirms without a server request", async () => {
  harness = await folderHarness("contract-b-first-confirm", {
    items: { "core.note": [row(0)] },
    confirm: false,
  });
  const before = harness.server.requests.length;
  const restore = await harness.folder.restore();
  expect(restore.ok).toBe(false);
  if (!restore.ok) expect(restore.refusal.raw).toContain("first_sync_waiting");
  expect((await harness.folder.confirm()).ok).toBe(true);
  expect(harness.server.requests).toHaveLength(before);
  const status = await harness.folder.status();
  expect(status.ok && status.value.first_sync).toBeUndefined();
});

it("keeps every built-in machine, temporary and secret name outside admission", async () => {
  const machine = [
    ".DS_Store",
    "Thumbs.db",
    "._note",
    ".Spotlight-V100",
    ".Trashes",
    "Icon\r",
    "desktop.ini",
  ];
  const temporary = [
    "note.swp",
    "note~",
    ".#note",
    "#note#",
    "~$note",
    "note.tmp",
    ".~lock.note#",
    "note___jb_tmp___",
    "note___jb_old___",
    "note.crdownload",
    "note.crswap",
    "note.part",
    "note.download",
  ];
  const secrets = [
    ".env",
    ".env.example",
    "server.pem",
    "Deck.key",
    "cert.p12",
    "cert.pfx",
    "id_rsa.pub",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".git-credentials",
    "credentials",
    "appcredentials.json",
    "credentials.db",
  ];
  harness = await folderHarness("contract-b-builtins", {
    settings: {
      query: { types: ["core.note", "core.file"] },
      include: ["*", ...machine, ...temporary, ...secrets],
      ignore: secrets.map((name) => `!${name}`),
    },
  });
  for (const name of [...machine, ...temporary, ...secrets])
    writeFileSync(join(harness.dir, name), "private fixture bytes");
  writeFileSync(join(harness.dir, "allowed.md"), "a note\n");
  const scan = await harness.folder.scan();
  expect(scan.ok && scan.value.created).toBe(1);
  expect(scan.ok && [...scan.value.secrets].sort()).toEqual(
    [...secrets].sort(),
  );
  const queue = await harness.folder.device().queue();
  expect(
    queue.ok && queue.value.filter((r) => r.kind === "create_item"),
  ).toHaveLength(1);
});

it("reports every built-in package extension without scanning its contents", async () => {
  harness = await folderHarness("contract-b-packages");
  const packages = [
    "app",
    "bundle",
    "pages",
    "numbers",
    "key",
    "photoslibrary",
    "xcodeproj",
    "rtfd",
  ].map((ext) => `Thing.${ext.toUpperCase()}`);
  for (const name of packages) {
    mkdirSync(join(harness.dir, name));
    writeFileSync(join(harness.dir, name, "inside.md"), "inside\n");
  }
  writeFileSync(join(harness.dir, "outside.md"), "outside\n");
  const scan = await harness.folder.scan();
  expect(scan.ok && scan.value.created).toBe(1);
  expect(
    scan.ok && scan.value.directories.map((d) => [d.path, d.flag]).sort(),
  ).toEqual(packages.map((p) => [p, "package"]).sort());
});

it.each(["CAFÉ.md", "Cafe\u0301.md"])(
  "does not send a placement for an equivalent rename to %s",
  async (name) => {
    harness = await folderHarness("contract-b-case-rename", {
      items: {
        "core.note": [
          {
            item: {
              ...row(0).item,
              properties: { ...row(0).item.properties, title: "Café" },
            },
          },
        ],
      },
    });
    const edges = new EdgeDoor();
    scriptFolderWrites(harness, { edges });
    expect((await harness.folder.push()).ok).toBe(true);
    const id = row(0).item.id;
    expect(idIn(harness, "Café.md")).toBe(id);
    expect(edges.placements(harness.settings.id).get(id)).toBe("Café.md");
    const before = await harness.folder.device().queue();
    expect(before.ok).toBe(true);
    expect(before.ok && before.value).toContainEqual(
      expect.objectContaining({ kind: "create_edge", verdict: "accepted" }),
    );
    const edgeWrites = () =>
      harness!.server.requests.filter(
        (r) => r.pathname.startsWith("/edges") && r.method !== "GET",
      );
    const beforeWrites = edgeWrites().length;

    renameSync(join(harness.dir, "Café.md"), join(harness.dir, name));
    expect((await harness.folder.scan()).ok).toBe(true);
    const after = await harness.folder.device().queue();
    expect(after.ok && after.value.map((write) => write.id)).toEqual(
      before.ok && before.value.map((write) => write.id),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(edgeWrites()).toHaveLength(beforeWrites);

    renameSync(join(harness.dir, name), join(harness.dir, "Elsewhere.md"));
    expect((await harness.folder.scan()).ok).toBe(true);
    const moved = await harness.folder.device().queue();
    expect(moved.ok && moved.value).toContainEqual(
      expect.objectContaining({
        kind: "update_edge",
        body: expect.objectContaining({ properties: { path: "Elsewhere.md" } }),
      }),
    );
    expect((await harness.folder.push()).ok).toBe(true);
    expect(edgeWrites().slice(beforeWrites)).toContainEqual(
      expect.objectContaining({
        method: "PATCH",
        body: expect.stringContaining('"path":"Elsewhere.md"'),
      }),
    );
    expect(edges.placements(harness.settings.id).get(id)).toBe("Elsewhere.md");
  },
);

it("does not scan a symlinked file or directory even when included", async () => {
  harness = await folderHarness("contract-b-links", {
    files: { "source.md": "source\n" },
  });
  symlinkSync(join(harness.dir, "source.md"), join(harness.dir, "alias.md"));
  mkdirSync(join(harness.dir, "actual"));
  writeFileSync(join(harness.dir, "actual", "real.md"), "real\n");
  symlinkSync(join(harness.dir, "actual"), join(harness.dir, "linked"));
  const scan = await harness.folder.scan();
  expect(scan.ok && scan.value.created).toBe(2);
  const status = await harness.folder.status();
  expect(status.ok && status.value.files.map((f) => f.path).sort()).toEqual([
    "actual/real.md",
    "source.md",
  ]);
});

it("reports purged paused files without promising that restore can recover their items", async () => {
  const rows = Array.from({ length: 6 }, (_, n) => row(n));
  harness = await folderHarness("contract-b-purged-pause", {
    items: { "core.note": rows },
    settings: tight,
    events: [
      copyReplay(
        "4",
        rows
          .slice(0, 3)
          .map((r, n) =>
            copyItemEvent(
              String(n + 2),
              "item.purged",
              wireItem({ ...r.item, state: "trashed" }),
            ),
          ),
      ),
    ],
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const paused = await harness.folder.pull();
  expect(paused.ok && paused.value.paused).toBe(3);
  const status = await harness.folder.status();
  expect(status.ok).toBe(true);
  if (!status.ok) return;
  const gone = status.value.files.filter((f) =>
    /^Note [012]\.md$/.test(f.path),
  );
  expect(gone).toHaveLength(3);
  for (const file of gone) {
    expect(file.flag).toBe("removal");
    expect(file.reason).toContain("purged");
    expect(file.reason).not.toContain("brings its item back");
  }
  const restored = await harness.folder.restore();
  expect(restored.ok && restored.value.restored).toBe(0);
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(true);
  const confirmed = await harness.folder.confirm();
  expect(confirmed.ok && confirmed.value.removed).toBe(3);
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
});

it("applies include negation, ignore precedence and case-normalized patterns", async () => {
  harness = await folderHarness("contract-b-list-composition", {
    settings: {
      query: { types: ["core.note"] },
      include: ["*.MD", "!excluded.md", ".hidden.md"],
      ignore: ["ignored.md"],
    },
  });
  for (const name of ["allowed.md", "excluded.md", "IGNORED.md", ".hidden.md"])
    writeFileSync(join(harness.dir, name), "note\n");
  const scan = await harness.folder.scan();
  expect(scan.ok && scan.value.created).toBe(2);
  const status = await harness.folder.status();
  expect(status.ok && status.value.files.map((f) => f.path).sort()).toEqual([
    ".hidden.md",
    "allowed.md",
  ]);
});

it("reports a bound file as unreached when settings exclude it", async () => {
  harness = await folderHarness("contract-b-unreached-status", {
    items: { "core.note": [row(0)] },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const settingsPath = join(harness.dir, ".marfa", "folder.yaml");
  // The bound file's item is pinned, and the hydration reads every pin from
  // the server before it lays its listings down.
  harness.server.copyAnswer("GET", `/items/${row(0).item.id}`, () =>
    answers.updated(wireItem(row(0).item)),
  );
  // The stored server settings are read by a fresh hydration, not inferred
  // from an unsent edit of the local settings file.
  harness.settings.settings = {
    query: { types: ["core.note"] },
    ignore: ["*.md"],
  };
  harness.settings.version += 1;
  expect((await harness.folder.hydrate()).ok).toBe(true);
  const status = await harness.folder.status();
  expect(
    status.ok && status.value.files.find((f) => f.path === "Note 0.md")?.status,
  ).toBe("unreached");
  expect(existsSync(settingsPath)).toBe(true);
});

it("refuses a pull during first sync and uses the directory as it stands after confirmation", async () => {
  harness = await folderHarness("contract-b-first-current", {
    hydrate: false,
    items: { "core.note": [row(0)] },
    files: { "old.md": "old\n" },
    confirm: false,
  });
  const pulled = await harness.folder.pull();
  expect(!pulled.ok && pulled.refusal.raw).toContain("first_sync_waiting");
  writeFileSync(join(harness.dir, "later.md"), "later\n");
  expect((await harness.folder.confirm()).ok).toBe(true);
  const scanned = await harness.folder.scan();
  expect(scanned.ok && scanned.value.created).toBe(1);
  const status = await harness.folder.status();
  expect(
    status.ok && status.value.files.find((f) => f.path === "later.md")?.waits,
  ).toContain("create");
});

it("does not confirm a paused deletion for a file put back since the pause", async () => {
  harness = await folderHarness("contract-b-confirm-returned", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const original = readFileSync(join(harness.dir, "Note 0.md"));
  for (const n of [0, 1, 2]) rmSync(join(harness.dir, `Note ${String(n)}.md`));
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  writeFileSync(join(harness.dir, "Note 0.md"), original);
  await pastTheGrace();
  const confirmed = await harness.folder.confirm();
  expect(confirmed.ok && confirmed.value.deleted).toBe(2);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok &&
      queued.value
        .filter((r) => r.kind === "delete_item")
        .map((r) => r.item_id)
        .sort(),
  ).toEqual([row(1).item.id, row(2).item.id]);
  expect(readFileSync(join(harness.dir, "Note 0.md"))).toEqual(original);
});

it("keeps the item of a paused removal's file that returned under another name", async () => {
  harness = await folderHarness("contract-b-confirm-renamed", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const away = tempFolder("contract-b-confirm-renamed-away");
  for (const n of [0, 1, 2])
    renameSync(
      join(harness.dir, `Note ${String(n)}.md`),
      join(away, `Note ${String(n)}.md`),
    );
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  renameSync(join(away, "Note 0.md"), join(harness.dir, "moved.md"));
  await pastTheGrace();
  const confirmed = await harness.folder.confirm();
  // The two files gone under every name are the witness that the
  // confirmation lets go of what it proves gone.
  expect(confirmed.ok && confirmed.value.deleted).toBe(2);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok &&
      queued.value
        .filter((r) => r.kind === "delete_item")
        .map((r) => r.item_id)
        .sort(),
  ).toEqual([row(1).item.id, row(2).item.id]);
  const status = await harness.folder.status();
  expect(
    status.ok && status.value.files.find((f) => f.path === "moved.md")?.item_id,
  ).toBe(row(0).item.id);
});

it("keeps the item of a paused removal's file that returned under a name another file holds", async () => {
  harness = await folderHarness("contract-b-confirm-held", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  await onCaseSensitiveVolume(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  // Beside the folder, on its volume, so the moves keep each file's identity.
  const away = join(harness.dir, "..", "away");
  mkdirSync(away);
  for (const n of [0, 1, 2])
    renameSync(
      join(harness.dir, `Note ${String(n)}.md`),
      join(away, `Note ${String(n)}.md`),
    );
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  // `Note 3.md` holds the name, so the returned file is held, not read.
  renameSync(join(away, "Note 0.md"), join(harness.dir, "note 3.md"));
  await pastTheGrace();
  const confirmed = await harness.folder.confirm();
  // The two files gone under every name are the witness.
  expect(confirmed.ok && confirmed.value.deleted).toBe(2);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok &&
      queued.value
        .filter((r) => r.kind === "delete_item")
        .map((r) => r.item_id)
        .sort(),
  ).toEqual([row(1).item.id, row(2).item.id]);
  const status = await harness.folder.status();
  const held = status.ok
    ? status.value.files.find((f) => f.path === "note 3.md")
    : undefined;
  expect([held?.flag, held?.item_id]).toEqual(["name", row(0).item.id]);
});

it("keeps the item of a paused removal's file that returned under a name the folder does not send", async () => {
  harness = await folderHarness("contract-b-confirm-skipped", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const away = tempFolder("contract-b-confirm-skipped-away");
  for (const n of [0, 1, 2])
    renameSync(
      join(harness.dir, `Note ${String(n)}.md`),
      join(away, `Note ${String(n)}.md`),
    );
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  renameSync(join(away, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  await pastTheGrace();
  const confirmed = await harness.folder.confirm();
  expect(confirmed.ok && confirmed.value.deleted).toBe(2);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok &&
      queued.value
        .filter((r) => r.kind === "delete_item")
        .map((r) => r.item_id)
        .sort(),
  ).toEqual([row(1).item.id, row(2).item.id]);
  const status = await harness.folder.status();
  const skipped = status.ok
    ? status.value.files.find((f) => f.path === "Note 0.bin")
    : undefined;
  expect([skipped?.flag, skipped?.item_id]).toEqual(["query", row(0).item.id]);
});

it("trashes no item whose file moved to a name the folder does not send", async () => {
  harness = await folderHarness("contract-b-sweep-skipped", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
    },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  rmSync(join(harness.dir, "Note 1.md"));
  const first = await harness.folder.scan();
  expect(
    first.ok && [
      first.value.missing,
      first.value.carried,
      first.value.unreached,
    ],
    JSON.stringify(first),
  ).toEqual([1, 1, 0]);
  await pastTheGrace();
  const swept = await harness.folder.scan();
  // The witness: the file gone under every name is trashed in the same sweep.
  expect(swept.ok && swept.value.trashed, JSON.stringify(swept)).toEqual([
    "Note 1.md",
  ]);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok &&
      queued.value
        .filter((r) => r.kind === "delete_item")
        .map((r) => r.item_id),
  ).toEqual([row(1).item.id]);
});

it("trashes a note saved by replacing its file and then renamed to a name the folder does not send", async () => {
  harness = await folderHarness("contract-b-replaced-skipped", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const { dir } = harness;
  const at = (name: string) => join(dir, name);
  // The witness: a file renamed without the save keeps its item.
  renameSync(at("Note 1.md"), at("Note 1.bin"));
  writeFileSync(
    at("Note 0.new"),
    `${readFileSync(at("Note 0.md"), "utf8")}more\n`,
  );
  renameSync(at("Note 0.new"), at("Note 0.md"));
  renameSync(at("Note 0.md"), at("Note 0.bin"));
  expect((await harness.folder.scan()).ok).toBe(true);
  await pastTheGrace();
  const swept = await harness.folder.scan();
  expect(swept.ok && [swept.value.trashed, swept.value.carried]).toEqual([
    ["Note 0.md"],
    1,
  ]);
});

it("flags a pull's item with the file that carries it, as no download", async () => {
  harness = await folderHarness("contract-b-pull-carried", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
    },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  rmSync(join(harness.dir, "Note 1.md"));
  const scanned = await harness.folder.scan();
  expect(scanned.ok && scanned.value.missing, JSON.stringify(scanned)).toBe(1);
  const pulled = await harness.folder.pull();
  expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
  const flagged = pulled.ok ? pulled.value.flagged : [];
  const carried = flagged.find((file) => file.item === row(0).item.id);
  expect([carried?.path, carried?.flag]).toEqual(["Note 0.md", "carried"]);
  expect(carried?.reason).toContain("Note 0.bin");
  expect(pulled.ok && pulled.value.unwritten, JSON.stringify(pulled)).toBe(0);
  expect(existsSync(join(harness.dir, "Note 0.md"))).toBe(false);
});

async function itemWrites(made: FolderHarness) {
  const queued = await made.folder.device().queue();
  return queued.ok
    ? queued.value
        .filter((r) => r.kind.endsWith("_item"))
        .map((r) => [r.kind, r.item_id])
    : undefined;
}

const unsent = {
  query: { types: ["core.note"] },
  removal_threshold: { files: 100, fraction: 1 },
};

async function carried(made: FolderHarness, name: string) {
  const status = await made.folder.status();
  return (status.ok ? status.value.files : []).find(
    (file) => file.path === name,
  );
}

async function carriedIn(made: FolderHarness) {
  return {
    "Note 0.bin": (await carried(made, "Note 0.bin"))?.item_id,
    "Note 0.md": (await carried(made, "Note 0.md"))?.item_id,
  };
}

const notesIn = (made: FolderHarness) =>
  readdirSync(made.dir)
    .filter((name) => !name.startsWith("."))
    .sort();

it("keeps a note bound to the file that carries it when another note is moved onto its old name", async () => {
  harness = await folderHarness("contract-b-carried-path-other", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  const moved = await harness.folder.scan();
  expect(moved.ok && moved.value.carried, JSON.stringify(moved)).toBe(1);
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
  const names = notesIn(harness);
  for (const pass of ["first", "second"]) {
    const scanned = await harness.folder.push();
    expect(
      scanned.ok && [scanned.value.scan.created, scanned.value.scan.carried],
      `${pass}: ${JSON.stringify(scanned)}`,
    ).toEqual([0, 1]);
    const theirs = readFileSync(join(harness.dir, "Note 0.md"));
    const pulled = await harness.folder.pull();
    expect(
      pulled.ok && [
        pulled.value.written,
        pulled.value.moved,
        pulled.value.beside,
      ],
      `${pass}: ${JSON.stringify(pulled)}`,
    ).toEqual([0, 0, 0]);
    const flagged = (pulled.ok ? pulled.value.flagged : []).find(
      (file) => file.item === row(0).item.id,
    );
    expect([flagged?.path, flagged?.flag]).toEqual(["Note 0.md", "carried"]);
    expect(flagged?.reason).toContain("Note 0.bin");
    expect(notesIn(harness)).toEqual(names);
    expect(readFileSync(join(harness.dir, "Note 0.md"))).toEqual(theirs);
  }
  expect((await carried(harness, "Note 0.md"))?.item_id).toBe(row(1).item.id);
  expect((await carried(harness, "Note 0.bin"))?.item_id).toBe(row(0).item.id);

  renameSync(join(harness.dir, "Note 0.bin"), join(harness.dir, "Back.md"));
  const back = await harness.folder.push();
  expect(
    back.ok && [back.value.scan.renamed, back.value.scan.created],
    JSON.stringify(back),
  ).toEqual([1, 0]);
  expect((await carried(harness, "Back.md"))?.item_id).toBe(row(0).item.id);
  expect(
    harness.server.requests.filter((request) => request.method === "DELETE"),
  ).toEqual([]);
  expect(
    harness.server.requests.filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    ),
  ).toEqual([]);
});

it("keeps a note whose file and another note's file are renamed in one scan, and writes a file again for one whose file is gone", async () => {
  harness = await folderHarness("contract-b-carried-path-one-scan", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
  // The witness: with the first file's bytes gone, its item has no file, and the pull writes one.
  renameSync(join(harness.dir, "Note 3.md"), join(harness.dir, "Note 2.md"));
  const scanned = await harness.folder.scan();
  expect(
    scanned.ok && [scanned.value.carried, scanned.value.renamed],
    JSON.stringify(scanned),
  ).toEqual([1, 2]);
  const pulled = await harness.folder.pull();
  expect(pulled.ok && pulled.value.written, JSON.stringify(pulled)).toBe(1);
  expect(notesIn(harness)).toEqual([
    "Note 0.bin",
    "Note 0.md",
    "Note 2 (2).md",
    "Note 2.md",
    "Note 4.md",
    "Note 5.md",
  ]);
  expect((await carried(harness, "Note 0.md"))?.item_id).toBe(row(1).item.id);
  expect((await carried(harness, "Note 0.bin"))?.item_id).toBe(row(0).item.id);
});

it("sends a new file at the path of a file the folder does not send as a new item, and keeps that file's item", async () => {
  harness = await folderHarness("contract-b-carried-path-new", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  writeFileSync(join(harness.dir, "Note 0.md"), "a different note\n");
  // The witness: a file saved anew at a path whose file went is its edit.
  rmSync(join(harness.dir, "Note 1.md"));
  writeFileSync(join(harness.dir, "Note 1.md"), "the words, saved again\n");
  const sent = await harness.folder.scan();
  expect(
    sent.ok && [sent.value.created, sent.value.updated, sent.value.carried],
    JSON.stringify(sent),
  ).toEqual([1, 1, 1]);
  expect(
    (sent.ok ? sent.value.flagged : []).filter(
      (file) => file.flag === "waiting",
    ),
  ).toEqual([]);
  const writes = (await itemWrites(harness)) ?? [];
  expect(writes.map(([kind]) => kind).sort()).toEqual([
    "create_item",
    "update_item",
  ]);
  expect(writes).toContainEqual(["update_item", row(1).item.id]);
  expect((await carried(harness, "Note 0.bin"))?.item_id).toBe(row(0).item.id);
  renameSync(join(harness.dir, "Note 0.bin"), join(harness.dir, "Moved.md"));
  const back = await harness.folder.scan();
  expect(
    back.ok && [back.value.created, back.value.renamed],
    JSON.stringify(back),
  ).toEqual([0, 1]);
  expect((await carried(harness, "Moved.md"))?.item_id).toBe(row(0).item.id);
});

it("follows a file the folder does not send through a save and a rename while another file has its old path, and trashes nothing", async () => {
  harness = await folderHarness("contract-b-carried-path-followed", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  expect((await harness.folder.scan()).ok).toBe(true);
  writeFileSync(join(harness.dir, "Note 0.md"), "a different note\n");
  expect((await harness.folder.scan()).ok).toBe(true);
  // Saved as many editors save, which gives the file a new identity.
  writeFileSync(join(harness.dir, "Note 0.bin.tmp"), "the words, saved\n");
  renameSync(
    join(harness.dir, "Note 0.bin.tmp"),
    join(harness.dir, "Note 0.bin"),
  );
  for (const name of ["Note 0.bin", "Note 0.dat"]) {
    if (name !== "Note 0.bin")
      renameSync(join(harness.dir, "Note 0.bin"), join(harness.dir, name));
    const scanned = await harness.folder.scan();
    expect(
      scanned.ok && [
        scanned.value.created,
        scanned.value.updated,
        scanned.value.missing,
        scanned.value.carried,
      ],
      `${name}: ${JSON.stringify(scanned)}`,
    ).toEqual([0, 0, 0, 1]);
    expect((await carried(harness, name))?.item_id).toBe(row(0).item.id);
  }
  await pastTheGrace();
  const swept = await harness.folder.scan();
  expect(swept.ok && swept.value.trashed, JSON.stringify(swept)).toEqual([]);
  const writes = (await itemWrites(harness)) ?? [];
  expect(writes.map(([kind]) => kind)).toEqual(["create_item"]);
});

it("leaves a note moved onto another's path unsent while a file that may carry the other cannot be read", async () => {
  harness = await folderHarness("contract-b-carried-path-unread", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  await onCaseSensitiveVolume(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  // `Note 3.md` holds the name, so the renamed file is held, not read.
  const carrier = join(harness.dir, "note 3.md");
  renameSync(join(harness.dir, "Note 0.md"), carrier);
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
  chmodSync(carrier, 0o000);
  try {
    const scanned = await harness.folder.scan();
    const waits = (scanned.ok ? scanned.value.flagged : []).find(
      (file) => file.path === "Note 0.md",
    );
    expect(waits?.flag, JSON.stringify(scanned)).toBe("waiting");
    expect(waits?.reason).toContain("note 3.md");
    const pulled = await harness.folder.pull();
    expect(pulled.ok && pulled.value.written, JSON.stringify(pulled)).toBe(0);
  } finally {
    chmodSync(carrier, 0o600);
  }
  // The witness: read again, the file is the first note's, and the other takes the path.
  const again = await harness.folder.scan();
  expect(
    again.ok && [again.value.carried, again.value.renamed],
    JSON.stringify(again),
  ).toEqual([1, 1]);
  expect((await carried(harness, "note 3.md"))?.item_id).toBe(row(0).item.id);
  expect((await carried(harness, "Note 0.md"))?.item_id).toBe(row(1).item.id);
  expect(await itemWrites(harness)).not.toContainEqual([
    "delete_item",
    row(0).item.id,
  ]);
});

it("holds the delete of a carried note whose file is gone while another note has its old path", async () => {
  harness = await folderHarness("contract-b-carried-path-taken", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  expect((await harness.folder.scan()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
  expect((await harness.folder.scan()).ok).toBe(true);
  rmSync(join(harness.dir, "Note 0.bin"));
  // The witness: a file gone from a path no other file took is trashed past the grace.
  rmSync(join(harness.dir, "Note 2.md"));
  expect((await harness.folder.scan()).ok).toBe(true);
  await pastTheGrace();
  const swept = await harness.folder.scan();
  expect(swept.ok && swept.value.trashed, JSON.stringify(swept)).toEqual([
    "Note 2.md",
  ]);
  const held = await harness.folder.held();
  expect(
    held.ok && held.value.held.map((file) => [file.path, file.item]),
    JSON.stringify(held),
  ).toEqual([["Note 0.md", row(0).item.id]]);
  expect(held.ok && held.value.held[0]?.reason).toContain("Note 0.bin");
  const pulled = await harness.folder.pull();
  expect(pulled.ok && pulled.value.written, JSON.stringify(pulled)).toBe(0);
  const deletes = async () =>
    (await itemWrites(harness!))?.filter(([kind]) => kind === "delete_item");
  expect(await deletes()).toEqual([["delete_item", row(2).item.id]]);
  const trashed = await harness.folder.trashHeld(["Note 0.md"]);
  expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
  expect(await deletes()).toContainEqual(["delete_item", row(0).item.id]);
  expect((await carried(harness, "Note 0.md"))?.item_id).toBe(row(1).item.id);
});

it("holds the delete of a carried note whose file another note's file replaced", async () => {
  harness = await folderHarness("contract-b-carrier-replaced", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  await onCaseSensitiveVolume(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  // `Note 3.md` holds the name, so the renamed file is held, not read.
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "note 3.md"));
  const moved = await harness.folder.scan();
  expect(moved.ok && moved.value.carried, JSON.stringify(moved)).toBe(1);
  const copy = join(harness.dir, "..", "copy.md");
  writeFileSync(copy, readFileSync(join(harness.dir, "Note 3.md")));
  renameSync(copy, join(harness.dir, "note 3.md"));
  // The witness: a file gone from a path, with no file that carried it, is trashed past the grace.
  rmSync(join(harness.dir, "Note 2.md"));
  expect((await harness.folder.scan()).ok).toBe(true);
  await pastTheGrace();
  const swept = await harness.folder.scan();
  expect(swept.ok && swept.value.trashed, JSON.stringify(swept)).toEqual([
    "Note 2.md",
  ]);
  const held = await harness.folder.held();
  expect(
    held.ok && held.value.held.map((file) => [file.path, file.item]),
    JSON.stringify(held),
  ).toEqual([["Note 0.md", row(0).item.id]]);
});

it("holds the delete of a note whose file the folder does not send, once another note's file is moved over it", async () => {
  harness = await folderHarness("contract-b-carrier-moved-over", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  const moved = await harness.folder.scan();
  expect(moved.ok && moved.value.carried, JSON.stringify(moved)).toBe(1);
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.bin"));
  // The witness: a file gone from a path, with no file that carried it, is trashed past the grace.
  rmSync(join(harness.dir, "Note 2.md"));
  expect((await harness.folder.scan()).ok).toBe(true);
  await pastTheGrace();
  const swept = await harness.folder.scan();
  expect(
    swept.ok && [swept.value.trashed, swept.value.carried],
    JSON.stringify(swept),
  ).toEqual([["Note 2.md"], 1]);
  const held = await harness.folder.held();
  expect(
    held.ok && held.value.held.map((file) => [file.path, file.item]),
    JSON.stringify(held),
  ).toEqual([["Note 0.md", row(0).item.id]]);
});

it("lets go of a carried note that leaves the folder and leaves the file that carried it, and keeps one whose file was edited", async () => {
  harness = await departing("contract-b-carried-departed");
  for (const n of [0, 1])
    renameSync(
      join(harness.dir, `Note ${String(n)}.md`),
      join(harness.dir, `Note ${String(n)}.bin`),
    );
  const scanned = await harness.folder.scan();
  expect(scanned.ok && scanned.value.carried, JSON.stringify(scanned)).toBe(2);
  writeFileSync(join(harness.dir, "Note 1.bin"), "edited since\n");
  const bytes = readFileSync(join(harness.dir, "Note 0.bin"));
  const pulled = await harness.folder.pull();
  expect(
    pulled.ok && [pulled.value.removed, pulled.value.kept],
    JSON.stringify(pulled),
  ).toEqual([1, 2]);
  // The witness: the file of a note that leaves with them, under a name the folder sends, is removed.
  expect(existsSync(join(harness.dir, "Note 2.md"))).toBe(false);
  expect(readFileSync(join(harness.dir, "Note 0.bin"))).toEqual(bytes);
  expect(readFileSync(join(harness.dir, "Note 1.bin"), "utf8")).toBe(
    "edited since\n",
  );
  expect((await carried(harness, "Note 0.bin"))?.item_id).toBeUndefined();
  expect((await carried(harness, "Note 1.bin"))?.item_id).toBe(row(1).item.id);
});

it("upgrades a store whose record of missing files names the file that carries a note, and keeps the note carried", async () => {
  harness = await folderHarness("contract-b-carried-upgrade", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  expect((await harness.folder.scan()).ok).toBe(true);
  const store = join(harness.dir, ".marfa", "core.sqlite");
  asStoreBeforeCarriedRecords(store);
  renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
  await pastTheGrace();
  const scanned = await harness.folder.scan();
  expect(
    scanned.ok && [
      scanned.value.carried,
      scanned.value.missing,
      scanned.value.trashed,
    ],
    JSON.stringify(scanned),
  ).toEqual([1, 0, []]);
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(notesIn(harness)).toEqual([
    "Note 0.bin",
    "Note 0.md",
    "Note 2.md",
    "Note 3.md",
    "Note 4.md",
    "Note 5.md",
  ]);
  expect((await carried(harness, "Note 0.bin"))?.item_id).toBe(row(0).item.id);
  expect((await carried(harness, "Note 0.md"))?.item_id).toBe(row(1).item.id);
});

it("sends each save that keeps a backup by renaming the file as the item's edit", async () => {
  harness = await folderHarness("contract-b-backup-save", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
    },
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  // A text note carries no ID line, so only its path and identity name it.
  const note = join(harness.dir, "Kept.txt");
  writeFileSync(note, "body\n");
  const pushed = await harness.folder.push();
  expect(pushed.ok && pushed.value.scan.created, JSON.stringify(pushed)).toBe(
    1,
  );
  const bound = async () => {
    const status = await harness!.folder.status();
    return (status.ok ? status.value.files : []).find(
      (file) => file.path === "Kept.txt",
    );
  };
  const item = (await bound())?.item_id;
  expect(item).toBeDefined();
  for (const save of [1, 2, 3]) {
    // `sed -i.bak` renames the file to `Kept.txt.bak` and writes anew.
    await execute("sed", ["-i.bak", `s/^body.*/body, save ${save}/`, note]);
    expect(readFileSync(`${note}.bak`, "utf8")).not.toContain(`save ${save}`);
    const scanned = await harness.folder.scan();
    expect(
      scanned.ok && [
        scanned.value.created,
        scanned.value.updated,
        scanned.value.carried,
      ],
      `save ${save}: ${JSON.stringify(scanned)}`,
    ).toEqual([0, 1, 0]);
    expect(
      (scanned.ok ? scanned.value.flagged : []).filter(
        (file) => file.flag === "waiting",
      ),
    ).toEqual([]);
    const updates = (await itemWrites(harness))?.filter(
      ([kind, id]) => kind === "update_item" && id === item,
    );
    expect(updates).toHaveLength(save);
  }
  expect((await bound())?.item_id).toBe(item);
  // The witness: a file of another name carries the item, so a new file at
  // its path is another note.
  renameSync(note, join(harness.dir, "Kept.bin"));
  writeFileSync(note, "a different note\n");
  const other = await harness.folder.scan();
  expect(
    other.ok && [other.value.created, other.value.carried],
    JSON.stringify(other),
  ).toEqual([1, 1]);
});

it("takes a new file at the path of a file the folder does not send as that file's edit once the other file is gone too", async () => {
  harness = await folderHarness("contract-b-carried-path-edit", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
    },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
  const moved = await harness.folder.scan();
  expect(moved.ok && moved.value.missing, JSON.stringify(moved)).toBe(0);
  rmSync(join(harness.dir, "Note 0.bin"));
  writeFileSync(join(harness.dir, "Note 0.md"), "the words, saved again\n");
  const saved = await harness.folder.scan();
  expect(
    saved.ok && [saved.value.created, saved.value.updated],
    JSON.stringify(saved),
  ).toEqual([0, 1]);
  expect(await itemWrites(harness)).toEqual([["update_item", row(0).item.id]]);
  const pulled = await harness.folder.pull();
  expect(
    pulled.ok && pulled.value.flagged.filter((f) => f.item === row(0).item.id),
    JSON.stringify(pulled),
  ).toEqual([]);
});

function itemRequests(made: FolderHarness, method: string) {
  return made.server.requests.filter(
    (request) =>
      request.method === method && request.pathname.startsWith("/items"),
  );
}

async function sentinel(made: FolderHarness, name: string) {
  const before = itemRequests(made, "POST").length;
  writeFileSync(join(made.dir, name), `---\ntitle: ${name}\n---\nbody\n`);
  await vi.waitFor(
    () => {
      expect(itemRequests(made, "POST").length).toBeGreaterThan(before);
    },
    { timeout: 30_000, interval: 200 },
  );
}

it("trashes no item a watch's quick passes meet while a file the folder does not send carries it", async () => {
  harness = await folderHarness("contract-b-watch-skipped", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: {
      query: { types: ["core.note"] },
      removal_threshold: { files: 100, fraction: 1 },
    },
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  const made = harness;
  const deleted = () =>
    itemRequests(made, "DELETE").map((request) =>
      request.pathname.split("/").at(-1),
    );
  const watching = harness.folder.watch();
  try {
    // The witness: a file deleted while the watch runs is sent as a delete.
    rmSync(join(harness.dir, "Note 1.md"));
    await vi.waitFor(
      () => {
        expect(deleted()).toEqual([row(1).item.id]);
      },
      { timeout: 30_000, interval: 200 },
    );
    renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
    await sentinel(harness, "first.md");
    writeFileSync(join(harness.dir, "c.bin"), "other bytes");
    await sentinel(harness, "second.md");
    await pastTheGrace();
    writeFileSync(join(harness.dir, "d.bin"), "other bytes");
    await sentinel(harness, "third.md");
    // A delete made after them is sent after anything they let go.
    rmSync(join(harness.dir, "Note 2.md"));
    await vi.waitFor(
      () => {
        expect(deleted()).toContain(row(2).item.id);
      },
      { timeout: 30_000, interval: 200 },
    );
    expect(deleted()).toEqual([row(1).item.id, row(2).item.id]);
    rmSync(join(harness.dir, "Note 0.bin"));
    await vi.waitFor(
      () => {
        expect(deleted()).toContain(row(0).item.id);
      },
      { timeout: 30_000, interval: 200 },
    );
    expect(watching.running(), watching.stderr).toBe(true);
  } finally {
    await watching.stop();
  }
});

it("keeps both notes while a watch hears a note renamed to a name the folder does not send and another moved onto its path", async () => {
  harness = await folderHarness("contract-b-watch-carried-path", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  const made = harness;
  const names = () =>
    notesIn(made).filter((name) => !/^(first|last)/.test(name));
  const watching = harness.folder.watch();
  try {
    renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
    await sentinel(harness, "first.md");
    renameSync(join(harness.dir, "Note 1.md"), join(harness.dir, "Note 0.md"));
    await sentinel(harness, "first-again.md");
    const expected = [
      "Note 0.bin",
      "Note 0.md",
      "Note 2.md",
      "Note 3.md",
      "Note 4.md",
      "Note 5.md",
    ];
    expect(names()).toEqual(expected);
    expect(await carriedIn(harness)).toEqual({
      "Note 0.bin": row(0).item.id,
      "Note 0.md": row(1).item.id,
    });
    // The witness: a file deleted while the watch runs is sent as a delete, after anything the renames let go.
    rmSync(join(harness.dir, "Note 2.md"));
    await vi.waitFor(
      () => {
        expect(
          itemRequests(made, "DELETE").map((request) => request.pathname),
        ).toEqual([`/items/${row(2).item.id}`]);
      },
      { timeout: 30_000, interval: 200 },
    );
    renameSync(join(harness.dir, "Note 0.bin"), join(harness.dir, "Back.md"));
    await vi.waitFor(
      async () => {
        expect((await carried(made, "Back.md"))?.item_id).toBe(row(0).item.id);
      },
      { timeout: 30_000, interval: 200 },
    );
    await sentinel(harness, "last.md");
    expect(names()).toEqual([
      "Back.md",
      "Note 0.md",
      "Note 3.md",
      "Note 4.md",
      "Note 5.md",
    ]);
    expect(itemRequests(made, "DELETE")).toHaveLength(1);
    expect(watching.running(), watching.stderr).toBe(true);
  } finally {
    await watching.stop();
  }
});

it("sends a new file a watch finds at the path of a file the folder does not send, and holds that file's item once the file is deleted", async () => {
  harness = await folderHarness("contract-b-watch-new-at-carried", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: unsent,
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  const made = harness;
  const watching = harness.folder.watch();
  try {
    renameSync(join(harness.dir, "Note 0.md"), join(harness.dir, "Note 0.bin"));
    await sentinel(harness, "first.md");
    writeFileSync(join(harness.dir, "Note 0.md"), "a different note\n");
    await vi.waitFor(
      () => {
        expect(
          itemRequests(made, "POST").filter(
            (request) =>
              request.pathname === "/items" &&
              (
                JSON.parse(request.body) as {
                  properties?: { title?: string };
                }
              ).properties?.title === "Note 0",
          ),
        ).toHaveLength(1);
      },
      { timeout: 30_000, interval: 200 },
    );
    rmSync(join(harness.dir, "Note 0.bin"));
    await vi.waitFor(
      async () => {
        const held = await made.folder.held();
        expect(held.ok && held.value.held.map((file) => file.item)).toEqual([
          row(0).item.id,
        ]);
      },
      { timeout: 30_000, interval: 200 },
    );
    await pastTheGrace();
    // The witness: a file deleted while the watch runs is sent as a delete.
    rmSync(join(harness.dir, "Note 2.md"));
    await vi.waitFor(
      () => {
        expect(itemRequests(made, "DELETE").length).toBeGreaterThan(0);
      },
      { timeout: 30_000, interval: 200 },
    );
    expect(
      itemRequests(made, "DELETE").map((request) => request.pathname),
    ).toEqual([`/items/${row(2).item.id}`]);
    expect(
      itemRequests(made, "PATCH").filter(
        (request) => request.pathname === `/items/${row(0).item.id}`,
      ),
    ).toEqual([]);
    expect(watching.running(), watching.stderr).toBe(true);
  } finally {
    await watching.stop();
  }
});

it("keeps a paused removal unsure while part of the folder cannot be read", async () => {
  harness = await folderHarness("contract-b-confirm-unread", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  for (const n of [0, 1, 2]) rmSync(join(harness.dir, `Note ${String(n)}.md`));
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  const sealed = join(harness.dir, "sealed");
  mkdirSync(sealed);
  chmodSync(sealed, 0o000);
  try {
    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.deleted).toBe(0);
    expect(
      confirmed.ok && confirmed.value.unsure.map((f) => f.path).sort(),
    ).toEqual(["Note 0.md", "Note 1.md", "Note 2.md"]);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((r) => r.kind === "delete_item"),
    ).toEqual([]);
  } finally {
    chmodSync(sealed, 0o700);
  }
  const rescanned = await harness.folder.scan();
  expect(rescanned.ok && rescanned.value.paused).toBe(3);
  await pastTheGrace();
  const released = await harness.folder.confirm();
  expect(released.ok && released.value.deleted).toBe(3);
});

it("keeps a paused removal unsure while a missing file's path cannot be read", async () => {
  harness = await folderHarness("contract-b-confirm-unread-path", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  const sub = join(harness.dir, "sub");
  mkdirSync(sub);
  for (const n of [0, 1, 2, 3])
    renameSync(
      join(harness.dir, `Note ${String(n)}.md`),
      join(sub, `Note ${String(n)}.md`),
    );
  expect((await harness.folder.scan()).ok).toBe(true);
  const away = tempFolder("contract-b-confirm-unread-path-away");
  for (const n of [0, 1, 2, 3])
    renameSync(
      join(sub, `Note ${String(n)}.md`),
      join(away, `Note ${String(n)}.md`),
    );
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(4);
  renameSync(join(away, "Note 0.md"), join(sub, "Note 0.md"));
  await pastTheGrace();
  chmodSync(sub, 0o000);
  onCleanup(() => chmodSync(sub, 0o700));
  try {
    const confirmed = await harness.folder.confirm();
    expect(confirmed.ok && confirmed.value.deleted).toBe(0);
    expect(
      confirmed.ok && confirmed.value.unsure.map((f) => f.path).sort(),
    ).toEqual([
      "sub/Note 0.md",
      "sub/Note 1.md",
      "sub/Note 2.md",
      "sub/Note 3.md",
    ]);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((r) => r.kind === "delete_item"),
    ).toEqual([]);
  } finally {
    chmodSync(sub, 0o700);
  }
  // The witness: once the path can be read, the file back in it keeps its
  // item, and the three gone under every name stay held until the person
  // trashes them.
  const rescanned = await harness.folder.scan();
  expect(rescanned.ok, JSON.stringify(rescanned)).toBe(true);
  expect(rescanned.ok && rescanned.value.trashed).toEqual([]);
  const gone = ["sub/Note 1.md", "sub/Note 2.md", "sub/Note 3.md"];
  const held = await harness.folder.held();
  expect(held.ok && held.value.held.map((f) => f.path).sort()).toEqual(gone);
  const released = await harness.folder.trashHeld(gone);
  expect(released.ok && released.value.trashed.sort()).toEqual(gone);
  const status = await harness.folder.status();
  expect(
    status.ok &&
      status.value.files.find((f) => f.path === "sub/Note 0.md")?.item_id,
  ).toBe(row(0).item.id);
});

it.each(["include", "ignore"] as const)(
  "refuses an invalid %s pattern before admission",
  async (list) => {
    await expect(
      folderHarness(`contract-b-invalid-${list}`, {
        settings: { query: { types: ["core.note"] }, [list]: ["a{b"] },
      }),
    ).rejects.toThrow(/pattern|glob/i);
  },
);

it("refuses every parent component in a placement even when it climbs back inside", async () => {
  const rows = [row(0), row(1)];
  harness = await folderHarness("contract-b-parent-path", {
    items: { "core.note": rows },
    hydrate: false,
  });
  Object.assign(rows[0]!.item, {
    edges: {
      "in-folder": {
        data: [
          wireEdge({
            id: "01a00000-0000-7000-8000-000000004444",
            from_id: rows[0]!.item.id,
            to_id: harness.settings.id,
            edge_type: "in-folder",
            properties: { path: "Elsewhere/../inside.md" },
          }),
        ],
        next_cursor: null,
      },
    },
  });
  expect((await harness.folder.hydrate()).ok).toBe(true);
  const pulled = await harness.folder.pull();
  expect(pulled.ok && [pulled.value.outside, pulled.value.written]).toEqual([
    1, 1,
  ]);
  expect(existsSync(join(harness.dir, "inside.md"))).toBe(false);
  expect(existsSync(join(harness.dir, "Note 1.md"))).toBe(true);
});

it.each(["create", "edit"] as const)(
  "preserves a document after a request-too-large %s refusal",
  async (kind) => {
    harness = await folderHarness(`contract-b-size-refusal-${kind}`, {
      items: { "core.note": kind === "edit" ? [row(0)] : [] },
    });
    if (kind === "edit") expect((await harness.folder.pull()).ok).toBe(true);
    const path = join(harness.dir, kind === "edit" ? "Note 0.md" : "new.md");
    const before =
      kind === "edit" ? readFileSync(path, "utf8") : "new document\n";
    const bytes = before + "changed\n";
    writeFileSync(path, bytes);
    scriptWrites(harness.server, {
      create: [refusal(413, "request_too_large", "request body too large")],
      update: [refusal(413, "request_too_large", "request body too large")],
      read: [
        kind === "edit"
          ? answers.updated(wireItem(row(0).item))
          : refusal(404, "item_not_found", "no item"),
      ],
      edges: [refusal(403, "edge_type_not_permitted", "no placement")],
    });
    harness.server.copyAnswer(
      "GET",
      /^\/edges\/[^/]+$/,
      refusal(404, "edge_not_found", "no edge"),
    );
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      pushed.ok &&
        pushed.value.drain.verdicts.some(
          (v) => v.verdict === "refused" && v.reason === "request_too_large",
        ),
    ).toBe(true);
    expect(readFileSync(path, "utf8")).toBe(bytes);
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files.find(
          (f) => f.path === (kind === "edit" ? "Note 0.md" : "new.md"),
        )?.flag,
    ).toBe(kind === "edit" ? "refused" : "lost");
    expect(
      status.ok &&
        status.value.files.find(
          (f) => f.path === (kind === "edit" ? "Note 0.md" : "new.md"),
        )?.reason,
    ).toContain("request");
  },
);

it("warns at the exact JSON-encoded size boundary including escaped text", async () => {
  const prefix = "---\ntype: user.large_text\n---\n";
  const limit = 943718;
  const plain = (size: number) =>
    prefix + "x".repeat(size - JSON.stringify(prefix).length);
  const escapedCount = Math.floor((limit - JSON.stringify(prefix).length) / 2);
  const escaped =
    prefix +
    '"'.repeat(escapedCount) +
    "x".repeat((limit - JSON.stringify(prefix).length) % 2);
  expect(JSON.stringify(plain(limit - 1)).length).toBe(limit - 1);
  expect(JSON.stringify(plain(limit)).length).toBe(limit);
  expect(JSON.stringify(escaped).length).toBe(limit);
  harness = await folderHarness("contract-b-size-boundary", {
    settings: { query: { types: ["user.large_text"] } },
    catalog: typeCatalog([
      wireType("user.large_text", {
        bodyField: "body",
        fields: {
          title: { type: "string" },
          body: { type: "string", max_length: 1_000_000 },
        },
      }),
    ]),
  });
  writeFileSync(join(harness.dir, "below.md"), plain(limit - 1));
  writeFileSync(join(harness.dir, "at.md"), plain(limit));
  writeFileSync(join(harness.dir, "escaped.md"), escaped);
  const scanned = await harness.folder.scan();
  expect(scanned.ok && scanned.value.created).toBe(3);
  expect(
    scanned.ok && scanned.value.warnings.map((f) => f.path).sort(),
  ).toEqual(["at.md", "escaped.md"]);
  if (scanned.ok)
    for (const warning of scanned.value.warnings)
      expect(warning.reason).toContain(`${String(limit)} bytes`);
  const status = await harness.folder.status();
  expect(
    status.ok &&
      status.value.files
        .filter((f) => f.warning !== undefined)
        .map((f) => f.path)
        .sort(),
  ).toEqual(["at.md", "escaped.md"]);
});

it("keeps confirmed missing files unsure while another registered folder is unavailable", async () => {
  harness = await folderHarness("contract-b-confirm-unsure", {
    items: { "core.note": Array.from({ length: 6 }, (_, n) => row(n)) },
    settings: tight,
  });
  second = await folderHarness("contract-b-confirm-peer", {
    sharing: { server: harness.server, key: KEY },
    registry: harness.registry,
    settings: { query: { types: ["core.bookmark"] } },
  });
  expect((await harness.folder.pull()).ok).toBe(true);
  for (const n of [0, 1, 2]) rmSync(join(harness.dir, `Note ${String(n)}.md`));
  const paused = await harness.folder.scan();
  expect(paused.ok && paused.value.paused).toBe(3);
  await pastTheGrace();
  const away = second.dir + "-away";
  renameSync(second.dir, away);
  try {
    const result = await harness.folder.device().root<{
      deleted: number;
      unsure: Array<{ path: string; reason: string }>;
    }>(["folders", "confirm", harness.dir]);
    expect(result.ok && result.value.deleted).toBe(0);
    expect(result.ok && result.value.unsure.map((f) => f.path).sort()).toEqual([
      "Note 0.md",
      "Note 1.md",
      "Note 2.md",
    ]);
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok && queued.value.filter((r) => r.kind === "delete_item"),
    ).toEqual([]);
  } finally {
    renameSync(away, second.dir);
  }
  const rescanned = await harness.folder.scan();
  expect(rescanned.ok && rescanned.value.paused).toBe(0);
  expect(rescanned.ok && rescanned.value.trashed).toEqual([]);
  const held = await harness.folder.held();
  expect(held.ok && held.value.held.map((f) => f.path).sort()).toEqual([
    "Note 0.md",
    "Note 1.md",
    "Note 2.md",
  ]);
  const before = await harness.folder.device().queue();
  expect(
    before.ok && before.value.filter((r) => r.kind === "delete_item"),
  ).toEqual([]);
  const trashed = await harness.folder.trashHeld([
    "Note 0.md",
    "Note 1.md",
    "Note 2.md",
  ]);
  expect(trashed.ok && trashed.value.trashed.sort()).toEqual([
    "Note 0.md",
    "Note 1.md",
    "Note 2.md",
  ]);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok && queued.value.filter((r) => r.kind === "delete_item"),
  ).toHaveLength(3);
});

it("registers the resolved directory, followed folder and store identity", async () => {
  harness = await folderHarness("contract-b-registry-store");
  const registry = JSON.parse(readFileSync(harness.registry, "utf8")) as {
    folders: Array<{ dir: string; folder: string; store: string }>;
  };
  expect(registry.folders).toHaveLength(1);
  expect(registry.folders[0]).toMatchObject({
    dir: realpathSync(harness.dir),
    folder: harness.settings.id,
    store: expect.any(String),
  });
  expect(registry.folders[0]!.store.length).toBeGreaterThan(0);
});

async function fileHarness(label: string) {
  const bytes = Buffer.from("file bytes");
  const item = {
    id: row(0).item.id,
    type: "core.file",
    version: 1,
    properties: {
      title: "file.bin",
      blob_ref: hashOf(bytes),
      mime_type: "application/octet-stream",
      executable: false,
    },
  };
  const made = await folderHarness(label, {
    settings: { query: { types: ["core.file", "core.note"] } },
    items: { "core.file": [{ item }], "core.note": [row(1)] },
    events: [
      copyReplay("3", [
        copyItemEvent(
          "2",
          "item.updated",
          wireItem({
            ...item,
            version: 2,
            properties: { ...item.properties, executable: true },
          }),
        ),
        copyItemEvent("3", "item.created", wireItem(row(2).item)),
      ]),
    ],
  });
  scriptBlob(made.server, bytes);
  return made;
}

it("applies execute bits only where each read bit is set", async () => {
  harness = await fileHarness("contract-b-execute-bits");
  expect((await harness.folder.pull()).ok).toBe(true);
  chmodSync(join(harness.dir, "file.bin"), 0o640);
  expect((await harness.folder.scan()).ok).toBe(true);
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(statSync(join(harness.dir, "file.bin")).mode & 0o777).toBe(0o750);
});

it("leaves executable permissions alone when its permission probe fails", async () => {
  harness = await fileHarness("contract-b-no-permissions");
  expect((await harness.folder.pull()).ok).toBe(true);
  mkdirSync(join(harness.dir, ".marfa", ".permission-probe"));
  chmodSync(join(harness.dir, "file.bin"), 0o640);
  expect((await harness.folder.scan()).ok).toBe(true);
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(statSync(join(harness.dir, "file.bin")).mode & 0o777).toBe(0o640);
  const queued = await harness.folder.device().queue();
  expect(
    queued.ok && queued.value.filter((r) => r.kind === "update_item"),
  ).toEqual([]);
});

async function fault<T>(name: string, action: () => Promise<T>): Promise<T> {
  const previous = process.env.MARFA_TEST_FAULT;
  process.env.MARFA_TEST_FAULT = name;
  try {
    return await action();
  } finally {
    if (previous === undefined) delete process.env.MARFA_TEST_FAULT;
    else process.env.MARFA_TEST_FAULT = previous;
  }
}

describe("quarantine failures", ON_MACOS, () => {
  it("refuses a new downloaded file when quarantine marking fails and retries it", async () => {
    harness = await fileHarness("contract-b-quarantine-fails");
    const failed = await fault("quarantine-fails", () =>
      harness!.folder.pull(),
    );
    expect(failed.ok && [failed.value.unwritten, failed.value.written]).toEqual(
      [1, 1],
    );
    expect(existsSync(join(harness.dir, "file.bin"))).toBe(false);
    expect(existsSync(join(harness.dir, "Note 1.md"))).toBe(true);
    const recovered = await harness.folder.pull();
    expect(recovered.ok && recovered.value.written).toBe(1);
    expect(readFileSync(join(harness.dir, "file.bin"), "utf8")).toBe(
      "file bytes",
    );
  });

  it("keeps an existing file nonexecutable when quarantine marking fails", async () => {
    harness = await fileHarness("contract-b-quarantine-existing");
    expect((await harness.folder.pull()).ok).toBe(true);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    expect(
      (await fault("quarantine-fails", () => harness!.folder.pull())).ok,
    ).toBe(true);
    expect(statSync(join(harness.dir, "file.bin")).mode & 0o111).toBe(0);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(statSync(join(harness.dir, "file.bin")).mode & 0o111).toBe(0o111);
  });
});

it("keeps a file's permissions when a permission change is refused and continues pulling", async () => {
  harness = await fileHarness("contract-b-permission-fails");
  expect((await harness.folder.pull()).ok).toBe(true);
  expect((await harness.folder.scan()).ok).toBe(true);
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const failed = await fault("permission-change-fails", () =>
    harness!.folder.pull(),
  );
  expect(failed.ok && failed.value.written).toBe(1);
  expect(existsSync(join(harness.dir, "Note 2.md"))).toBe(true);
  expect(statSync(join(harness.dir, "file.bin")).mode & 0o111).toBe(0);
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(statSync(join(harness.dir, "file.bin")).mode & 0o111).toBe(0o111);
});

it("chooses a bound path before path order when names compare equal", async () => {
  harness = await folderHarness("contract-b-case-sensitive");
  const scratch = tempFolder("marfa-case-sensitive-");
  const mount = join(scratch, "volume");
  mkdirSync(mount);
  let attached = false;
  try {
    if (process.platform === "darwin") {
      const image = join(scratch, "case.sparseimage");
      await execute("hdiutil", [
        "create",
        "-size",
        "256m",
        "-type",
        "SPARSE",
        "-fs",
        "Case-sensitive APFS",
        "-volname",
        "conformance",
        image,
      ]);
      await execute("hdiutil", [
        "attach",
        image,
        "-mountpoint",
        mount,
        "-nobrowse",
        "-noautoopen",
      ]);
      attached = true;
      detachImageAtCleanup(mount);
    }
    const dir = join(mount, "notes");
    cpSync(harness.dir, dir, { recursive: true });
    rmSync(harness.dir, { recursive: true });
    harness.dir = dir;
    harness.folder = new CliFolder(dir, {
      binary: requireBinary(),
      url: harness.server.url,
      key: KEY,
      registry: harness.registry,
    });
    writeFileSync(join(dir, "alpha.md"), "already bound\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    writeFileSync(join(dir, "Alpha.md"), "unbound earlier path\n");
    writeFileSync(join(dir, "BETA.md"), "unbound earlier beta\n");
    writeFileSync(join(dir, "beta.md"), "unbound later beta\n");
    expect(statSync(join(dir, "alpha.md")).ino).not.toBe(
      statSync(join(dir, "Alpha.md")).ino,
    );
    const scanned = await harness.folder.scan();
    expect(scanned.ok && scanned.value.created).toBe(1);
    expect(
      scanned.ok && scanned.value.flagged.map((f) => [f.path, f.flag]).sort(),
    ).toEqual([
      ["Alpha.md", "name"],
      ["beta.md", "name"],
    ]);
    renameSync(join(dir, "Alpha.md"), join(dir, "distinct.md"));
    const renamed = await harness.folder.scan();
    expect(renamed.ok && renamed.value.created).toBe(1);
  } finally {
    if (attached) detachImage(mount);
    rmSync(scratch, { recursive: true, force: true });
  }
});

it.each(["yes", "no"])(
  "asks before first sync at a terminal and obeys %s",
  async (answer) => {
    harness = await folderHarness("contract-b-terminal", {
      items: { "core.note": [row(0)] },
      confirm: false,
    });
    const args = [
      requireBinary(),
      "folders",
      "add",
      harness.dir,
      "--folder",
      harness.settings.id,
      "--url",
      harness.server.url,
      "--key",
      KEY,
    ];
    const terminal = String.raw`
import errno, os, pty, select, signal, sys, time
answer = sys.argv[1]
pid, master = pty.fork()
if pid == 0:
    os.execv(sys.argv[2], sys.argv[2:])
output = b""
answered = False
finished = False
try:
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if not select.select([master], [], [], 0.1)[0]:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        output += chunk
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        if not answered and b"Go ahead? [y/N]" in output:
            os.write(master, (answer + "\n").encode())
            answered = True
    else:
        raise RuntimeError("terminal command did not finish")
    _, status = os.waitpid(pid, 0)
    finished = True
    sys.exit(os.waitstatus_to_exitcode(status))
finally:
    if not finished:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    os.close(master)
`;
    const { stdout: output } = await execute(
      "python3",
      ["-c", terminal, answer, ...args],
      {
        env: {
          ...process.env,
          ...keychainEnv(),
          MARFA_FOLDER_REGISTRY: harness.registry,
        },
      },
    );
    expect(output).toContain("Go ahead? [y/N]");
    const status = await harness.folder.status();
    expect(status.ok).toBe(true);
    if (status.ok)
      expect(status.value.first_sync !== undefined).toBe(answer === "no");
  },
);

it("keeps first sync confirmed after a failed landing and after adding the folder again", async () => {
  harness = await folderHarness("contract-b-confirm-persist", {
    items: { "core.note": [row(0)] },
    confirm: false,
  });
  expect((await harness.folder.confirm()).ok).toBe(true);
  const failed = await fault("sync-failure=Note 0.md", () =>
    harness!.folder.pull(),
  );
  expect(failed.ok && failed.value.unwritten).toBe(1);
  const status = await harness.folder.status();
  expect(status.ok && status.value.first_sync).toBeUndefined();
  const added = await harness.folder.add(harness.settings.id, {
    confirm: false,
  });
  expect(added.ok && added.value.first_sync.waiting).toBe(false);
  const recovered = await harness.folder.pull();
  expect(recovered.ok && recovered.value.written).toBe(1);
});

const restoredBodies = [
  ["embedded", "![](file.bin)\n"],
  ["attached", "the file is attached, not shown\n"],
];

it.each(restoredBodies)(
  "writes an archived %s file anew without counting it as put back",
  async (kind, body) => {
    const bytes = Buffer.from("embedded bytes");
    const host = row(0).item;
    host.properties.body = body;
    const file = {
      id: row(1).item.id,
      type: "core.file",
      version: 1,
      properties: {
        title: "file.bin",
        blob_ref: hashOf(bytes),
        mime_type: "application/octet-stream",
      },
    };
    harness = await folderHarness(`contract-b-restore-file-${kind}`, {
      settings: {
        query: { types: ["core.note"], state: ["active"] },
        removal_threshold: { files: 0, fraction: 0 },
      },
      items: { "core.note": [{ item: host }], "core.file": [{ item: file }] },
      edges: {
        "attached-to": [
          {
            id: "01a00000-0000-7000-8000-000000008888",
            from_id: file.id,
            to_id: host.id,
            edge_type: "attached-to",
          },
        ],
      },
      events: [
        copyReplay("2", [
          copyItemEvent(
            "2",
            "item.state_changed",
            wireItem({ ...file, state: "archived" }),
          ),
        ]),
      ],
    });
    let archived = false;
    harness.server.copyAnswer("GET", `/items/${file.id}`, () =>
      answers.updated(
        wireItem({ ...file, state: archived ? "archived" : "active" }),
      ),
    );
    scriptBlob(harness.server, bytes);
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(harness.dir, "file.bin"))).toEqual(bytes);
    rmSync(join(harness.dir, "file.bin"));
    const paused = await harness.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(1);
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    archived = true;
    const restored = await harness.folder.restore();
    expect(restored.ok && restored.value.put_back).toBe(0);
    expect(readFileSync(join(harness.dir, "file.bin"))).toEqual(bytes);
    const scan = await harness.folder.scan();
    expect(scan.ok && scan.value.missing).toBe(0);
  },
);

it("matches include names in NFC regardless of case and asks the server for a name once, in the form typed", async () => {
  harness = await folderHarness("contract-b-unicode-list", {
    settings: { query: { types: ["core.note"] }, include: ["CAFÉ.md"] },
  });
  writeFileSync(join(harness.dir, "Cafe\u0301.md"), "unicode note\n");
  writeFileSync(join(harness.dir, "other.md"), "other\n");
  const scan = await harness.folder.scan();
  expect(scan.ok && scan.value.created).toBe(1);
  await harness.stop();
  harness = undefined;
  const looked: string[] = [];
  harness = await folderHarness("contract-b-unicode-lookup", {
    lookup: (text) => {
      looked.push(text);
      return undefined;
    },
  });
  writeFileSync(join(harness.dir, "source.md"), "[[Café]]\n");
  scriptWrites(harness.server, {
    create: [refusal(413, "request_too_large", "fixture refuses create")],
    read: [refusal(404, "item_not_found", "fixture holds no item")],
  });
  harness.server.copyAnswer(
    "GET",
    /^\/edges\/[^/]+$/,
    refusal(404, "edge_not_found", "no edge"),
  );
  expect((await harness.folder.push()).ok).toBe(true);
  // The server folds the name, so one spelling is asked for both forms.
  expect(looked).toContain("Café");
  expect(looked).not.toContain("Cafe\u0301");
});

it.each(["ignore", "dot directory"])(
  "matches Unicode %s patterns with the folder name equivalence",
  async (kind) => {
    harness = await folderHarness("contract-b-unicode-other-lists", {
      settings: {
        query: { types: ["core.note"] },
        include: kind === "ignore" ? ["*"] : [".CAFÉ/**"],
        ignore: kind === "ignore" ? ["CAFÉ.md"] : [],
      },
    });
    if (kind === "ignore") {
      writeFileSync(join(harness.dir, "Cafe\u0301.md"), "excluded\n");
      writeFileSync(join(harness.dir, "witness.md"), "included\n");
    } else {
      mkdirSync(join(harness.dir, ".Cafe\u0301"));
      writeFileSync(
        join(harness.dir, ".Cafe\u0301", "inside.md"),
        "included\n",
      );
      mkdirSync(join(harness.dir, ".other"));
      writeFileSync(join(harness.dir, ".other", "outside.md"), "excluded\n");
    }
    const scan = await harness.folder.scan();
    expect(scan.ok && scan.value.created).toBe(1);
    const status = await harness.folder.status();
    expect(status.ok && status.value.files.map((file) => file.path)).toEqual([
      kind === "ignore" ? "witness.md" : ".Cafe\u0301/inside.md",
    ]);
  },
);

describe("exFAT volumes", ON_MACOS, () => {
  async function onExfat(
    made: FolderHarness,
    check: (dir: string) => Promise<void>,
  ) {
    const scratch = tempFolder("marfa-exfat-");
    const mount = join(scratch, "volume");
    mkdirSync(mount);
    const image = join(scratch, "volume.sparseimage");
    let attached = false;
    try {
      await execute("hdiutil", [
        "create",
        "-size",
        "256m",
        "-type",
        "SPARSE",
        "-fs",
        "ExFAT",
        "-volname",
        "conformance",
        image,
      ]);
      await execute("hdiutil", [
        "attach",
        image,
        "-mountpoint",
        mount,
        "-nobrowse",
        "-noautoopen",
      ]);
      attached = true;
      detachImageAtCleanup(mount);
      const dir = join(mount, "notes");
      cpSync(made.dir, dir, { recursive: true });
      rmSync(made.dir, { recursive: true });
      made.dir = dir;
      made.folder = new CliFolder(dir, {
        binary: requireBinary(),
        url: made.server.url,
        key: KEY,
        registry: made.registry,
      });
      await check(dir);
    } finally {
      if (attached) detachImage(mount);
      rmSync(scratch, { recursive: true, force: true });
    }
  }

  it("leaves file and item executable values alone on an exFAT volume", async () => {
    harness = await fileHarness("contract-b-exfat");
    expect((await harness.folder.pull()).ok).toBe(true);
    await onExfat(harness, async (dir) => {
      if (!harness) return;
      const path = join(dir, "file.bin");
      chmodSync(path, 0o644);
      expect(statSync(path).mode & 0o100).toBe(0o100);
      const originalMode = statSync(path).mode & 0o777;
      const scanned = await harness.folder.scan();
      expect(scanned.ok && scanned.value.updated).toBe(0);
      const item = await harness.folder.device().get(row(0).item.id);
      expect(item.ok && item.value.properties.executable).toBe(false);
      const queued = await harness.folder.device().queue();
      expect(
        queued.ok &&
          queued.value.filter((write) => write.kind === "update_item"),
      ).toEqual([]);
      expect((await harness.folder.pull()).ok).toBe(true);
      expect(statSync(path).mode & 0o777).toBe(originalMode);
      expect(readFileSync(path, "utf8")).toBe("file bytes");
    });
  });

  it("leaves an existing file unwritten, and a trashed item's file in place, on an exFAT volume", async () => {
    const [kept, going] = [row(0), row(1)];
    harness = await folderHarness("contract-b-exfat-replace", {
      items: { "core.note": [kept, going] },
      events: [
        copyReplay("3", [
          copyItemEvent(
            "2",
            "item.updated",
            wireItem({
              ...kept.item,
              version: 2,
              properties: {
                ...kept.item.properties,
                body: "changed elsewhere\n",
              },
            }),
          ),
          copyItemEvent(
            "3",
            "item.trashed",
            wireItem({ ...going.item, state: "trashed" }),
          ),
        ]),
      ],
    });
    scriptFolderWrites(harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    await onExfat(harness, async (dir) => {
      if (!harness) return;
      const before = readFileSync(join(dir, "Note 0.md"), "utf8");
      const caught = await harness.folder.device().catchUp();
      expect(caught.ok && caught.value.applied).toBe(2);
      const pulled = await harness.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        [pulled.value.rewritten, pulled.value.removed, pulled.value.unwritten],
        "a pull replaced or removed a file on a volume that can neither swap names nor rename without replacing",
      ).toEqual([0, 0, 2]);
      expect(readFileSync(join(dir, "Note 0.md"), "utf8")).toBe(before);
      expect(existsSync(join(dir, "Note 1.md"))).toBe(true);
      expect(
        pulled.value.flagged.map((file) => [file.path, file.flag]).sort(),
      ).toEqual([
        ["Note 0.md", "unwritten"],
        ["Note 1.md", "unwritten"],
      ]);
      expect(
        readdirSync(dir).filter((name) => name.startsWith(".marfa-")),
      ).toEqual([]);
    });
  });
});
