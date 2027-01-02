import { mkdirSync, readdirSync, rmSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import type {
  BulkEdgeResponse,
  BulkItemInput,
  BulkResponse,
} from "../../src/client/types.js";
import {
  collectionBody,
  collectionLinks,
  collectionTitle,
} from "../../src/utils/scale/collection-data.js";
import { api, connect, log, ok, Recorder, sleep, stateDir } from "./context.js";
import {
  EditedWatch,
  recordNoEdits,
  SPACING_MS,
  type EditFigures,
  type WatchedFolder,
} from "./edits.js";
import { createFolder, failureOf, folderKey } from "./folder.js";
import { cliEnv, runBounded } from "./processes.js";

const DEFAULT_NOTES = 1_500;
const PAGE = 250;
const EDGE_PAGE = 2_000;
const EDITS = 25;
const FIRST_PULL_LIMIT_MS = 4 * 60_000;
const READY_LIMIT_MS = 2 * 60_000;
const ARRIVAL_LIMIT_MS = 60_000;
const REST_LIMIT_MS = 30_000;
const EDITS_LIMIT_MS = 4 * 60_000;
const FIGURES: EditFigures = {
  toServer: "collection_edit_to_server",
  cpu: "collection_edit_cpu",
};

const note = (n: number, title: string, body: string): BulkItemInput => ({
  type: "core.note",
  source_id: `collection-${n}`,
  properties: { title, body },
});

function targetNotes(): number {
  const raw = process.env.MARFA_SCALE_COLLECTION_NOTES;
  if (raw === undefined || raw.trim() === "") return DEFAULT_NOTES;
  const notes = Number(raw);
  if (!Number.isSafeInteger(notes) || notes < 50) {
    throw new Error(
      `MARFA_SCALE_COLLECTION_NOTES is ${raw}; it needs a whole number of at least 50`,
    );
  }
  return notes;
}

/** Answers the IDs. Each page is atomic, so a page that is answered is written whole. */
async function writePage(
  path: "/items/bulk" | "/edges/bulk",
  body: object,
  key: string,
): Promise<string[]> {
  const answer = await api("POST", path, body, { ...connect(), key });
  if (!ok(answer)) {
    throw new Error(
      `${path} answered ${answer.status}: ${answer.text.slice(0, 300)}`,
    );
  }
  const { results } = answer.json() as BulkResponse | BulkEdgeResponse;
  return results.map(({ id }) => id as string);
}

/** The folder's own key writes the notes, so their source is the one the poll reads. Each link gets its `references` edge, which an app makes when it saves the note and a bulk write does not: a device counts a link as resolved only with it. */
async function writeNotes(
  root: string,
  notes: number,
  attempt: number,
  key: string,
): Promise<void> {
  const ids = [root];
  for (let from = 1; from <= notes; from += PAGE) {
    const items = Array.from(
      { length: Math.min(PAGE, notes - from + 1) },
      (_, i) =>
        note(
          from + i,
          collectionTitle(from + i, attempt),
          collectionBody(from + i, notes, attempt),
        ),
    );
    ids.push(...(await writePage("/items/bulk", { items }, key)));
  }
  const edges = ids.slice(1).flatMap((id, i) => [
    { from_id: root, to_id: id, edge_type: "parent-of" },
    ...collectionLinks(i + 1, notes).map((other) => ({
      from_id: id,
      to_id: ids[other],
      edge_type: "references",
    })),
  ]);
  for (let from = 0; from < edges.length; from += EDGE_PAGE) {
    await writePage(
      "/edges/bulk",
      { edges: edges.slice(from, from + EDGE_PAGE) },
      key,
    );
  }
}

/** The path of each note's file by its position, read from the directory: an error names how many have none. */
function pathsOf(dir: string, notes: number, attempt: number): string[] {
  const byTitle = new Map(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((path) => path.endsWith(".md"))
      .map((path) => [basename(path, ".md"), path]),
  );
  const paths = Array.from({ length: notes + 1 }, (_, n) =>
    byTitle.get(collectionTitle(n, attempt)),
  );
  const held = paths.filter((path) => path !== undefined);
  if (held.length < paths.length) {
    throw new Error(
      `the first pull left ${held.length} of ${paths.length} notes in the directory`,
    );
  }
  return held;
}

/** The copy is hydrated while the collection is its root alone, and the notes reach it as changes: a hydration asks the server for the whole collection, and the time that takes is `list_beneath`'s to show. */
async function firstPull(
  notes: number,
  attempt: number,
  source: string,
): Promise<WatchedFolder> {
  const root = resolve(stateDir(), "collection-bench");
  const dir = join(root, "notes");
  const registry = join(root, "folders.json");
  rmSync(root, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });

  const key = await folderKey("scale-collection", source);
  const [beneath = ""] = await writePage(
    "/items/bulk",
    { items: [note(0, collectionTitle(0, attempt), "The root.")] },
    key,
  );
  const folderId = await createFolder(registry, {
    title: "Scale collection",
    query: { types: ["core.note"], beneath },
    defaults: { type: "core.note" },
  });
  const env = cliEnv({ key, registry });
  const started = performance.now();
  const run = async (...args: string[]) => {
    const left = FIRST_PULL_LIMIT_MS - (performance.now() - started);
    const ran = await runBounded(
      ["folders", ...args],
      env,
      Math.max(1_000, left),
    );
    if (ran.exit !== 0) throw new Error(failureOf(ran, `folders ${args[0]}`));
    log(`folders ${args[0]} took ${(ran.ms / 1000).toFixed(1)} s`);
  };
  await run("add", dir, "--folder", folderId, "--yes");
  await run("hydrate", dir);
  await writeNotes(beneath, notes, attempt, key);
  // Not `pull`, which leaves the files' placements for the watch to send during the first edits.
  await run("push", dir);
  const paths = pathsOf(dir, notes, attempt);
  return {
    dir,
    source,
    key,
    registry,
    pathOf: (position) => paths[position] as string,
  };
}

/** One edit after another, each only once the last is on the server and the watch is at rest again, so that no figure holds the work of two. */
async function measureEdits(
  recorder: Recorder,
  watched: EditedWatch,
  notes: number,
): Promise<void> {
  await watched.warmUp(READY_LIMIT_MS);
  await sleep(SPACING_MS);
  watched.readCpu();
  const begun = performance.now();
  while (watched.edits < EDITS && performance.now() - begun < EDITS_LIMIT_MS) {
    const change = watched.edit(
      2 + Math.floor((watched.edits * (notes - 1)) / EDITS),
    );
    await watched.settle(ARRIVAL_LIMIT_MS, [change]);
    await watched.rest(REST_LIMIT_MS);
    await sleep(Math.max(0, change.wroteAt + SPACING_MS - performance.now()));
    watched.readCpu();
  }
  watched.record(
    recorder,
    FIGURES,
    watched.edits < EDITS
      ? `${watched.edits} of ${EDITS} edits fitted in the step's ${EDITS_LIMIT_MS / 60_000} minutes`
      : undefined,
  );
}

/** A rerun has notes, a source, a key and a directory of its own, so it counts nothing of the first run's. */
export async function collection(attempt = 0): Promise<void> {
  const recorder = new Recorder("collection");
  const notes = targetNotes();
  const source =
    attempt === 0 ? "scale-collection" : `scale-collection-${attempt}`;
  let watched: EditedWatch | undefined;
  try {
    watched = new EditedWatch(await firstPull(notes, attempt, source));
    await measureEdits(recorder, watched, notes);
  } catch (error) {
    recordNoEdits(recorder, FIGURES, error);
    throw error;
  } finally {
    await watched?.stop();
    recorder.finish();
  }
}
