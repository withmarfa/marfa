import { expect, it } from "vitest";
import type { CliDevice } from "../../device/cli-adapter.js";
import type { QueuedWrite } from "../../device/protocol.js";
import {
  note,
  parentOf,
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

const CONFLICT = ["blocked", "conflict_unresolved"];
const MET = ["refused", "invalid_transition"];

async function theirEdit(
  w: World,
  { id, version }: { id: string; version: number },
): Promise<void> {
  const title = `theirs over ${String(version)}`;
  const theirs = await w
    .client()
    .updateItem(id, { version, properties: { title } });
  expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
}

/** A note the device holds at the version before another writer's edit of it. */
async function changedNote(w: World): Promise<string> {
  const held = await note(w.client(), "first");
  value(await w.device.catchUp());
  await theirEdit(w, held);
  return held.id;
}

async function synced(device: CliDevice): Promise<void> {
  value(await device.drain());
  value(await device.catchUp());
}

async function shows(device: CliDevice, id: string): Promise<boolean> {
  return (await device.get(id)).ok;
}

async function serverShows(w: World, id: string): Promise<boolean> {
  return (await w.client().getItem(id)).ok;
}

async function settled(
  device: CliDevice,
  { id }: QueuedWrite,
): Promise<unknown[]> {
  const row = (await queue(device)).find((queued) => queued.id === id);
  return [row?.verdict, row?.reason];
}

const BINS = {
  delete: (device: CliDevice, id: string) => device.deleteItem(id),
  "named trash": (device: CliDevice, id: string) => device.trashNamedItem(id),
};

const UNBINS = {
  restore: (device: CliDevice, id: string) => device.restoreItem(id),
  transition: (device: CliDevice, id: string) =>
    device.transitionItem(id, "active"),
};

it.each([
  ["delete", "restore"],
  ["named trash", "restore"],
  ["delete", "transition"],
] as const)(
  "shows a note taken out of the bin again after its move there was blocked, by a %s and a %s",
  async (bin, unbin) => {
    const w = await world("undone-bin");
    const id = await changedNote(w);
    const moved = value(await BINS[bin](w.device, id));
    await synced(w.device);
    expect(await settled(w.device, moved)).toEqual(CONFLICT);
    // The witness: nothing has undone the blocked move, so it hides the note.
    expect(await shows(w.device, id)).toBe(false);

    const undone = value(await UNBINS[unbin](w.device, id));
    expect(await shows(w.device, id)).toBe(true);
    await synced(w.device);
    expect((await settled(w.device, undone))[0]).toBe("refused");
    expect(value(await w.device.get(id)).properties.title).toBe(
      "theirs over 1",
    );
    expect(await serverShows(w, id)).toBe(true);

    value(await w.device.forget());
    expect(await queue(w.device)).toMatchObject([
      { id: moved.id, verdict: "blocked", reason: "conflict_unresolved" },
    ]);
    value(await w.device.hydrate(["core.note"], "library"));
    expect(await shows(w.device, id)).toBe(true);

    value(await w.device.release({ id: moved.id }));
    expect(await shows(w.device, id)).toBe(false);
    await synced(w.device);
    expect(await serverShows(w, id)).toBe(false);
  },
  TIMEOUT,
);

it.each(["reason", "ID"] as const)(
  "shows a note taken out of the bin again where its blocked move there is released by %s before the restore is sent",
  async (by) => {
    const w = await world("undone-bin-released");
    const id = await changedNote(w);
    const moved = value(await w.device.deleteItem(id));
    await synced(w.device);
    expect(await settled(w.device, moved)).toEqual(CONFLICT);
    // The witness: the blocked move alone hides the note.
    expect(await shows(w.device, id)).toBe(false);

    const undone = value(await w.device.restoreItem(id));
    // By ID the move goes onto the version its refusal showed, so only a later edit blocks it again.
    if (by === "ID") {
      const { data } = await w.client().getItem(id);
      await theirEdit(w, { id, version: data.item.version });
    }
    const target =
      by === "ID" ? { id: moved.id } : { reason: "conflict_unresolved" };
    value(await w.device.release(target));
    await synced(w.device);
    expect(await settled(w.device, moved)).toEqual(CONFLICT);
    expect(await settled(w.device, undone)).toEqual(MET);
    expect(await shows(w.device, id)).toBe(true);
    expect(await serverShows(w, id)).toBe(true);
  },
  TIMEOUT,
);

it(
  "shows a note taken out of the bin again before any of it was sent, with no server reachable",
  async () => {
    const w = await world("undone-bin-offline");
    const id = await changedNote(w);
    const offline = w.device.reopen({ url: "http://127.0.0.1:9" });
    const moved = value(await offline.deleteItem(id));
    expect(await shows(offline, id)).toBe(false);
    const undone = value(await offline.restoreItem(id));
    await offline.drain();
    expect(await shows(offline, id)).toBe(true);

    await synced(w.device);
    expect(await settled(w.device, moved)).toEqual(CONFLICT);
    expect(await settled(w.device, undone)).toEqual(MET);
    expect(await shows(w.device, id)).toBe(true);
    expect(await serverShows(w, id)).toBe(true);
  },
  TIMEOUT,
);

it.each([
  ["took", "accepted", "accepted"],
  ["refused", "blocked", "refused"],
] as const)(
  "shows a note taken out of the bin again after the answer to its move there was lost, which the server %s",
  async (server, move, restore) => {
    const w = await world("undone-bin-lost");
    const held = await note(w.client(), "first");
    const { id } = held;
    value(await w.device.catchUp());
    if (server === "refused") await theirEdit(w, held);
    const moved = value(await w.device.deleteItem(id));
    w.loseAnswers((method, path) => method === "DELETE" && path.endsWith(id));
    await w.device.drain();
    expect(w.writes.map(({ line }) => line)).toContain(`DELETE /items/${id}`);
    expect(await serverShows(w, id)).toBe(server === "refused");
    const undone = value(await w.device.restoreItem(id));
    w.loseAnswers(() => false);

    await synced(w.device);
    expect((await settled(w.device, moved))[0]).toBe(move);
    expect((await settled(w.device, undone))[0]).toBe(restore);
    expect(w.writes.map(({ line }) => line)).toContain(
      `POST /items/${id}/restore`,
    );
    expect(await shows(w.device, id)).toBe(true);
    expect(await serverShows(w, id)).toBe(true);
  },
  TIMEOUT,
);

it(
  "keeps a note out of sight once it is moved into the bin again after it was taken out",
  async () => {
    const w = await world("undone-bin-again");
    const id = await changedNote(w);
    value(await w.device.deleteItem(id));
    await synced(w.device);
    value(await w.device.restoreItem(id));
    await synced(w.device);
    // The witness: the note shows until it is moved into the bin again.
    expect(await shows(w.device, id)).toBe(true);
    const { version } = value(await w.device.get(id));

    await theirEdit(w, { id, version });
    const again = value(await w.device.deleteItem(id));
    expect(await shows(w.device, id)).toBe(false);
    await synced(w.device);
    expect(await settled(w.device, again)).toEqual(CONFLICT);
    expect(await shows(w.device, id)).toBe(false);
  },
  TIMEOUT,
);

it(
  "shows a note and its child once the note is taken out of the bin again after its move there was blocked",
  async () => {
    const w = await world("undone-bin-child");
    const parent = await note(w.client(), "first");
    const child = await note(w.client(), "child");
    await parentOf(w.client(), parent.id, child.id);
    value(await w.device.catchUp());
    await theirEdit(w, parent);
    value(await w.device.deleteItem(parent.id));
    await synced(w.device);
    expect(await shows(w.device, parent.id)).toBe(false);
    value(await w.device.restoreItem(parent.id));
    await synced(w.device);
    for (const { id } of [parent, child]) {
      expect(await shows(w.device, id)).toBe(true);
      expect(await serverShows(w, id)).toBe(true);
    }
  },
  TIMEOUT,
);
