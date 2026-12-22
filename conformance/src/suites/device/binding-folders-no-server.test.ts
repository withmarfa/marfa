import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";
import { BindingDevice } from "../../device/binding-adapter.js";
import { folderHarness, requireModule, type FolderHarness } from "./harness.js";

let harness: FolderHarness | undefined;
let device: BindingDevice | undefined;
afterEach(async () => {
  await device?.close();
  await harness?.stop();
  device = undefined;
  harness = undefined;
});

it("syncs a folder with no server while a write waits: reports the write undelivered and writes out the copy it holds", async () => {
  harness = await folderHarness("binding-folder-no-server", {
    items: {
      "core.note": [
        {
          item: {
            id: "01a00000-0000-7000-8000-0000000c4297",
            version: 1,
            properties: { title: "Held", body: "from the server\n" },
          },
        },
      ],
    },
  });
  const held = join(harness.dir, "Held.md");
  // The witness: the hydration held the note and wrote no file for it.
  expect(existsSync(held)).toBe(false);
  device = await BindingDevice.start({
    module: requireModule(),
    store: join(harness.dir, "..", "binding.sqlite"),
    registry: harness.registry,
  });
  writeFileSync(
    join(harness.dir, "Waiting.md"),
    "---\ntitle: Waiting\n---\nbody\n",
  );
  const requests = harness.server.requests.length;

  const bound = device.folder(harness.dir);
  const synced = await bound.sync();

  expect(synced).toMatchObject({
    ok: true,
    value: {
      kind: "done",
      sync: {
        catchUpError: { code: "no_server" },
        pass: { drain: { answered: 0 } },
      },
    },
  });
  const drain =
    synced.ok && synced.value.kind === "done"
      ? synced.value.sync.pass.drain
      : undefined;
  expect(drain?.undelivered).toBeGreaterThan(0);
  const status = await bound.status();
  expect(status.ok && status.value.files).toContainEqual(
    expect.objectContaining({ path: "Waiting.md", state: "waiting" }),
  );
  expect(readFileSync(held, "utf8")).toContain("from the server");
  expect(harness.server.requests).toHaveLength(requests);
});
