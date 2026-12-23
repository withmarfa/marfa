import { chmodSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";
import { answers, writeAnswers } from "../../device/marfa-answers.js";
import type {
  BindingDrainReport,
  BindingFolder,
} from "../../device/binding-adapter.js";
import type { Answer } from "../../device/scripted-server.js";
import {
  bindingFolderHarness,
  type BindingFolderHarness,
} from "./binding-folders.shared.js";
import { EdgeDoor, scriptFolderWrites } from "./folders.shared.js";
import { hashOf } from "./harness.js";

/** The time a drain holds a create for is read from the engine's manual clock, which the command does not have. */

const ROUND_MS = 5 * 60_000;
const FILES = 120;

let harness: BindingFolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

/** A folder of files to upload, with what stands in for the answer to the upload of each number, counted from 1. */
async function uploading(
  label: string,
  standIn: (nth: number, taken: Answer) => Answer,
) {
  const started = await bindingFolderHarness(label, {
    settings: { query: { types: ["core.note", "core.file"] } },
  });
  harness = started;
  const edges = new EdgeDoor();
  const rows = scriptFolderWrites(started, { edges });
  let uploads = 0;
  started.server.answer("POST", "/blobs", (request) => {
    uploads += 1;
    return standIn(
      uploads,
      writeAnswers.uploaded(
        hashOf(request.raw),
        request.headers["content-type"] ?? "",
        request.raw.length,
      ),
    );
  });
  for (let at = 0; at < FILES; at += 1)
    writeFileSync(
      join(started.dir, `file-${String(at)}.bin`),
      `the bytes of file ${String(at)}`,
    );
  /** How many uploads the server was sent before each request at a door. */
  const uploadsBefore = (pathname: string): number[] => {
    const sent = started.server.requests.filter(
      (request) => request.method === "POST",
    );
    return sent.flatMap((request, at) =>
      request.pathname === pathname
        ? [sent.slice(0, at).filter((one) => one.pathname === "/blobs").length]
        : [],
    );
  };
  return { ...started, rows, edges, uploadsBefore };
}

async function push(bound: BindingFolder): Promise<BindingDrainReport> {
  const synced = await bound.sync();
  if (!synced.ok || synced.value.kind !== "done")
    throw new Error(JSON.stringify(synced));
  return synced.value.sync.pass.drain;
}

it("sends the creates of the files uploaded so far, and their placements, once five minutes have passed, and then the other uploads", async () => {
  const { device, bound, rows, uploadsBefore } = await uploading(
    "uploads-round",
    (nth, taken) =>
      nth === 60
        ? { kind: "gated", until: device.clock.advance(ROUND_MS), then: taken }
        : taken,
  );

  const drain = await push(bound);

  expect(uploadsBefore("/items/bulk")).toEqual([60, FILES]);
  expect(uploadsBefore("/edges/bulk")).toEqual([60, FILES]);
  expect(uploadsBefore("/items")).toEqual([]);
  expect(rows.size).toBe(FILES);
  expect(drain.undelivered).toBe(0);
  expect(drain.held).toBe(0);
  expect(drain.answered).toBe(3 * FILES);
});

it("tries once in the drain the bytes of a file it cannot read, and pages the others as their uploads go", async () => {
  const { device, bound, rows, uploadsBefore } = await uploading(
    "uploads-round-unreadable",
    (nth, taken) => {
      if (nth === 1)
        chmodSync(
          `${harness!.folder.store}.blobs/${hashOf(Buffer.from("the bytes of file 30")).slice("sha256:".length)}`,
          0o000,
        );
      return nth === 59
        ? { kind: "gated", until: device.clock.advance(ROUND_MS), then: taken }
        : taken;
    },
  );

  const drain = await push(bound);

  expect(uploadsBefore("/items/bulk")).toEqual([59, FILES - 1]);
  expect(uploadsBefore("/items")).toEqual([]);
  expect(rows.size).toBe(FILES - 1);
  expect(drain.undelivered, JSON.stringify(drain)).toBe(1);
  // Its create and its placement.
  expect(drain.held).toBe(2);
  expect(
    drain.verdicts.filter(
      (entry) => entry.kind === "upload_blob" && entry.verdict === undefined,
    ),
  ).toHaveLength(1);
});

it("counts every write a limit left after the creates of the first uploads were sent, and sends each once in the next push", async () => {
  const { device, bound, rows, edges, server } = await uploading(
    "uploads-round-limited",
    (nth, taken) => {
      if (nth === 60)
        return {
          kind: "gated",
          until: device.clock.advance(ROUND_MS),
          then: taken,
        };
      return nth === 70 ? answers.rateLimited() : taken;
    },
  );

  const limited = await push(bound);

  expect(rows.size).toBe(60);
  expect(edges.edges.size).toBe(60);
  const answered = 3 * 60 + 9;
  expect(limited.answered).toBe(answered);
  expect(
    limited.undelivered + limited.held,
    JSON.stringify({ ...limited, verdicts: undefined }),
  ).toBe(3 * FILES - answered);

  const second = await push(bound);

  expect(second.undelivered).toBe(0);
  expect(rows.size).toBe(FILES);
  expect(edges.edges.size).toBe(FILES);
  // The one more is the upload the server limited.
  expect(
    server.requests.filter((request) => request.pathname === "/blobs"),
  ).toHaveLength(FILES + 1);
});
