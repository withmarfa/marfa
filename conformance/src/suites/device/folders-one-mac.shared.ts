import { expect } from "vitest";
import {
  copyItemEvent,
  wireEdge,
  wireItem,
  type WireEdgeOptions,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import {
  KEY,
  folderHarness,
  scriptFolderItem,
  type FolderHarness,
} from "./harness.js";
import { type FolderSettings } from "../../device/cli-adapter.js";
import { type FolderDoor } from "../../device/folder-door.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import { EdgeDoor, scriptFolderWrites } from "./folders.shared.js";

export const SAME_FOLDER = Symbol("the same folder");

/** Past the grace a missing file is journaled for (`folder-files/delete-grace`). */
export async function pastTheGrace(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 6_000));
}

/** The creates the server was sent from the `from`th request on. */
export function createsSince(
  server: ScriptedServer,
  from: number,
): Array<Record<string, unknown>> {
  return server.requests
    .slice(from)
    .filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    )
    .map((request) => JSON.parse(request.body) as Record<string, unknown>);
}

/** The deletes the server was sent for an item. */
export function deletesOf(server: ScriptedServer, id: string): number {
  return server.requests.filter(
    (request) =>
      request.method === "DELETE" && request.pathname === `/items/${id}`,
  ).length;
}

/**
 * Two folders on one Mac: one server, one registry, each folder with its
 * own settings, directory and store. The first holds `items`; the item
 * doors and the stream are the shared server's. `attachments` are
 * `attached-to` edges the server holds already, drawn on their sources.
 * `SAME_FOLDER` makes the second a directory following the first's folder.
 */
export function oneMacKeeping(
  keep: (harness: FolderHarness, which: "first" | "second") => void,
) {
  return async function onOneMac(
    label: string,
    first: FolderSettings,
    other: FolderSettings | typeof SAME_FOLDER,
    rows: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>,
    before?: (server: ScriptedServer) => void,
    attachments: WireEdgeOptions[] = [],
  ): Promise<{
    edges: EdgeDoor;
    door: FolderDoor;
    a: FolderHarness;
    b: FolderHarness;
  }> {
    const edges = new EdgeDoor();
    for (const edge of attachments) edges.hold(edge);
    const drawn = (item: WireItemOptions): WireItemOptions => {
      const own = attachments.filter((edge) => edge.from_id === item.id);
      return own.length === 0
        ? item
        : {
            ...item,
            edges: {
              "attached-to": { data: own.map(wireEdge), next_cursor: null },
            },
          };
    };
    const a = await folderHarness(`${label}-a`, {
      settings: first,
      items: Object.fromEntries(
        Object.entries(rows).map(([type, held]) => [
          type,
          held.map((row) => ({ ...row, item: drawn(row.item) })),
        ]),
      ),
      ...(attachments.length > 0
        ? { edges: { "attached-to": attachments } }
        : {}),
      events: [edges.stream()],
    });
    keep(a, "first");
    // Before the item doors, whose read would answer for any id.
    const otherRow =
      other === SAME_FOLDER ? a.settings : scriptFolderItem(a.server, other);
    before?.(a.server);
    let door: FolderDoor | undefined;
    scriptFolderWrites(a, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    const b = await folderHarness(`${label}-b`, {
      sharing: { server: a.server, key: KEY },
      folder: otherRow,
      registry: a.registry,
    });
    keep(b, "second");
    return { edges, door: door!, a, b };
  };
}

/** The paths `folders held` lists for a folder, in order. */
export async function heldIn(h: FolderHarness): Promise<string[]> {
  const held = await h.folder.held();
  expect(held.ok, JSON.stringify(held)).toBe(true);
  return held.ok ? held.value.held.map((file) => file.path).sort() : [];
}

/**
 * The folder a file left scans, unless it has seen the file gone already,
 * waits out the grace and scans again. It sends no delete of the moved
 * file's item and holds the file for the person, across a later scan too.
 * `Gone.md`, deleted for real, is the witness that deletes are sent: the
 * same sweep holds it, since another folder is on the Mac, and its delete
 * is sent once the person trashes it.
 */
export async function heldAfterMove(
  a: FolderHarness,
  moved: { id: string; path: string },
  gone: string,
  options: { seen?: boolean } = {},
): Promise<void> {
  if (options.seen !== true) expect((await a.folder.push()).ok).toBe(true);
  await pastTheGrace();
  const swept = await a.folder.push();
  expect(swept.ok, JSON.stringify(swept)).toBe(true);
  if (!swept.ok) return;
  expect(
    deletesOf(a.server, moved.id),
    "a file moved to another folder was read as a delete once that folder let it go, and its item trashed",
  ).toBe(0);
  expect(swept.value.scan.unsure.map((file) => file.path)).toContain(
    moved.path,
  );
  expect(await heldIn(a)).toEqual(["Gone.md", moved.path].sort());
  // Unconfirmed, the trash is refused.
  const unasked = await a.folder
    .device()
    .root(["folders", "held", a.dir, "--trash", "Gone.md"]);
  expect(unasked.ok, JSON.stringify(unasked)).toBe(false);
  expect((await a.folder.push()).ok).toBe(true);
  expect(deletesOf(a.server, gone)).toBe(0);
  await trashHeldFiles(a, ["Gone.md"]);
  expect(deletesOf(a.server, gone)).toBe(1);
  expect(await heldIn(a)).toEqual([moved.path]);

  const later = await a.folder.push();
  expect(later.ok, JSON.stringify(later)).toBe(true);
  expect(deletesOf(a.server, moved.id)).toBe(0);
  expect(await heldIn(a)).toEqual([moved.path]);
}

/** Trashes held files' items as the person would, and sends the deletes. */
export async function trashHeldFiles(
  h: FolderHarness,
  paths: string[],
): Promise<void> {
  const trashed = await h.folder.trashHeld(paths);
  expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
  expect(trashed.ok && trashed.value.trashed).toEqual(paths);
  expect((await h.folder.push()).ok).toBe(true);
}

/** Keeps a held file's item, and checks no later scan trashes it. */
export async function keptHeld(
  a: FolderHarness,
  moved: { id: string; path: string },
  writeBack = false,
): Promise<void> {
  const kept = await a.folder.keepHeld([moved.path], { writeBack });
  expect(kept.ok, JSON.stringify(kept)).toBe(true);
  if (!kept.ok) return;
  expect(kept.value.kept).toEqual([moved.path]);
  expect(kept.value.written_back).toEqual(writeBack ? [moved.path] : []);
  expect(await heldIn(a)).toEqual([]);
  expect((await a.folder.push()).ok).toBe(true);
  await pastTheGrace();
  expect((await a.folder.push()).ok).toBe(true);
  expect(deletesOf(a.server, moved.id)).toBe(0);
}

/** Archives `item` on the server and tells the folders. */
export function archive(
  door: FolderDoor,
  edges: EdgeDoor,
  item: WireItemOptions,
  tags: string[],
): void {
  door.transition(item.id, "archived");
  edges.events.push(
    copyItemEvent(
      String(edges.events.length + 2),
      "item.updated",
      wireItem({ ...item, version: 2, state: "archived" }),
      { tags },
    ),
  );
}
