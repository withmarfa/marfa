import { chmodSync } from "node:fs";
import { expect } from "vitest";
import { pastTheGrace } from "../../utils/core-waits.js";
import {
  wireEdge,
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

export function deletesOf(server: ScriptedServer, id: string): number {
  return server.requests.filter(
    (request) =>
      request.method === "DELETE" && request.pathname === `/items/${id}`,
  ).length;
}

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

export async function heldIn(h: FolderHarness): Promise<string[]> {
  const held = await h.folder.held();
  expect(held.ok, JSON.stringify(held)).toBe(true);
  return held.ok ? held.value.held.map((file) => file.path).sort() : [];
}

/** Runs `during` while the directory of `h` cannot be read, so a delete waits for it. */
export async function whileUnread<T>(
  h: FolderHarness,
  during: () => Promise<T>,
): Promise<T> {
  chmodSync(h.dir, 0o000);
  try {
    return await during();
  } finally {
    chmodSync(h.dir, 0o755);
  }
}

export async function trashHeldFiles(
  h: FolderHarness,
  paths: string[],
): Promise<void> {
  const trashed = await h.folder.trashHeld(paths);
  expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
  expect(trashed.ok && trashed.value.trashed).toEqual(paths);
  expect((await h.folder.push()).ok).toBe(true);
}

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
