import { randomUUID } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { refusal, wireEdge } from "../../device/marfa-answers.js";
import type {
  WireEdgeOptions,
  WireItemOptions,
} from "../../device/marfa-answers.js";
import { folderHarness } from "./harness.js";
import type { FolderHarness } from "./harness.js";
import type { DoorItem, FolderDoor } from "../../device/folder-door.js";
import type { FolderSettings } from "../../device/cli-adapter.js";
import type { Answer, RecordedRequest } from "../../device/scripted-server.js";
import {
  EdgeDoor,
  put,
  scriptFolderWrites,
  sentCreates,
} from "./folders.shared.js";

export const ID = "01a00000-0000-7000-8000-0000000c0001";

export function note(
  version: number,
  body: string,
  tags: string[] = [],
): DoorItem {
  return {
    properties: { title: "Note", body },
    type: "core.note",
    source: "device-fixtures",
    source_id: null,
    version,
    tier: "library",
    tags,
  };
}

export function lined(version: number, body: string, id = ID): string {
  return `---\nmarfa_id: ${id}\nmarfa_version: ${version}\ntitle: Note\n---\n${body}`;
}

export function copies(h: FolderHarness): Array<Record<string, unknown>> {
  return sentCreates(h).filter((sent) => sent.conflicted_copy_of !== undefined);
}

export interface Restored {
  harness: FolderHarness;
  rows: Map<string, DoorItem>;
  edges: EdgeDoor;
}

export interface RestoredOptions {
  door?: (door: FolderDoor) => void;
  creating?: (answer: Answer, request: RecordedRequest) => Answer;
  /** An answer given instead of the door's to an update, which then applies nothing. */
  updating?: (request: RecordedRequest) => Answer | undefined;
  refuseCopies?: boolean;
  /** Where in the directory the file is written; `Note.md` with none. */
  at?: string;
  /** The original's in-folder path; with none the original has no placement in the folder. */
  placed?: string;
  settings?: FolderSettings;
  /** The item's properties at version 3. */
  properties?: Record<string, unknown>;
  /** Other notes the server holds beside the item. */
  others?: WireItemOptions[];
  /** The item's tags. */
  tags?: string[];
  /** Edges of the item the server holds, which a conflicted copy of it is given. */
  edges?: WireEdgeOptions[];
}

/** A folder over a directory another instance wrote: the item is at version 3 with "three", and its history holds 1 and 2. */
export async function restored(
  label: string,
  file: string | undefined,
  options: RestoredOptions = {},
): Promise<Restored> {
  let held: Map<string, DoorItem> | undefined;
  if (options.refuseCopies === true) {
    options.creating = (answer, request) => {
      const sent = JSON.parse(request.body) as Record<string, unknown>;
      if (sent.conflicted_copy_of === undefined) return answer;
      // The door writes the copy before this answer replaces its own, so the copy is taken back out.
      held?.delete(String(sent.id));
      return refusal(403, "forbidden", "The fixture refuses the copy");
    };
  }
  const edges = new EdgeDoor();
  const harness = await folderHarness(label, {
    items: {
      "core.note": [
        {
          item: {
            id: ID,
            version: 3,
            properties: options.properties ?? {
              title: "Note",
              body: "three\n",
            },
          },
          ...(options.tags === undefined ? {} : { tags: options.tags }),
        },
        ...(options.others ?? []).map((item) => ({ item })),
      ],
    },
    hydrate: false,
    // A watch pulls on the server's events, which the door logs as it answers.
    events: [edges.stream()],
    ...(options.settings === undefined ? {} : { settings: options.settings }),
  });
  if (options.placed !== undefined) {
    const edge: WireEdgeOptions = {
      id: randomUUID(),
      from_id: ID,
      to_id: harness.settings.id,
      edge_type: "in-folder",
      properties: { path: options.placed },
    };
    edges.hold(edge);
    harness.items["core.note"]![0]!.item.edges = {
      "in-folder": {
        data: [wireEdge(edges.edges.get(edge.id)!)],
        next_cursor: null,
      },
    };
  }
  for (const edge of options.edges ?? []) {
    edges.hold(edge);
    const item = harness.items["core.note"]![0]!.item;
    const listed = (item.edges ?? {}) as Record<string, { data: unknown[] }>;
    const type = edge.edge_type ?? "references";
    item.edges = {
      ...listed,
      [type]: {
        data: [
          ...(listed[type]?.data ?? []),
          wireEdge(edges.edges.get(edge.id)!),
        ],
        next_cursor: null,
      },
    };
  }
  const rows = scriptFolderWrites(harness, {
    edges,
    door: (door) => {
      door.keepHistory(ID, [note(1, "one\n"), note(2, "two\n")]);
      options.door?.(door);
    },
    ...(options.creating === undefined ? {} : { creating: options.creating }),
    ...(options.updating === undefined ? {} : { updating: options.updating }),
  });
  held = rows;
  const hydrated = await harness.folder.hydrate();
  if (!hydrated.ok) {
    await harness.stop();
    throw new Error(
      `the fixture could not hydrate: ${JSON.stringify(hydrated)}`,
    );
  }
  if (file !== undefined) put(harness, options.at ?? "Note.md", file);
  return { harness, rows, edges };
}

/** Another directory of the same folder, on this server: another Mac, or a second directory on one. */
export function anotherDirectory(
  harness: FolderHarness,
  label: string,
  options: { sameMac?: boolean } = {},
): Promise<FolderHarness> {
  return folderHarness(label, {
    sharing: { server: harness.server, key: "another-directory-key" },
    folder: harness.settings,
    hydrate: false,
    ...(options.sameMac === true ? { registry: harness.registry } : {}),
  });
}

/** Serves what the door holds now on the hydration doors, with each item's placements and its derived-from link, as a later hydration reads it. */
export function serveHeld(
  harness: FolderHarness,
  restoredFolder: Restored,
): void {
  const { rows, edges } = restoredFolder;
  harness.items["core.note"] = [...rows].map(([id, row]) => {
    const placements = [...edges.edges.values()].filter(
      (edge) => edge.from_id === id && edge.edge_type === "in-folder",
    );
    const own: Record<string, unknown> = {};
    if (placements.length > 0) {
      own["in-folder"] = {
        data: placements.map((edge) => wireEdge(edge)),
        next_cursor: null,
      };
    }
    if (row.derivedFrom !== undefined) {
      own["derived-from"] = {
        data: [
          wireEdge({
            id: row.derivedFrom.id,
            from_id: id,
            to_id: row.derivedFrom.target,
            edge_type: "derived-from",
          }),
        ],
        next_cursor: null,
      };
    }
    return {
      item: {
        id,
        version: row.version,
        type: row.type ?? "core.note",
        properties: row.properties,
        ...(row.source === undefined ? {} : { source: row.source }),
        ...(row.tier === undefined ? {} : { tier: row.tier }),
        ...(row.occurred_at === undefined
          ? {}
          : { occurred_at: row.occurred_at }),
        ...(row.state === undefined ? {} : { state: row.state }),
        ...(row.trashed === true
          ? { state: "trashed", trashed_at: "2026-09-19T00:00:00.000Z" }
          : {}),
        edges: own,
      },
      ...(row.tags === undefined ? {} : { tags: row.tags }),
    };
  });
}

/** Every Markdown file in the directory, by name, with the id and body it holds. */
export function filesIn(
  harness: FolderHarness,
): Record<string, { id: string | undefined; body: string }> {
  const found: Record<string, { id: string | undefined; body: string }> = {};
  for (const name of readdirSync(harness.dir)
    .filter((name) => name.endsWith(".md"))
    .sort()) {
    const text = readFileSync(join(harness.dir, name), "utf8");
    found[name] = {
      id: /^marfa_id: (.+)$/m.exec(text)?.[1],
      body: text.replace(/^---\n[\s\S]*?\n---\n/, ""),
    };
  }
  return found;
}
