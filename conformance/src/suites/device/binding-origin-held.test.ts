import { afterEach, describe, expect, it } from "vitest";
import { BindingDevice } from "../../device/binding-adapter.js";
import { answers } from "../../device/marfa-answers.js";
import { BUILT_FOR, ScriptedServer } from "../../device/scripted-server.js";
import { createsSent, takeCreates } from "./binding.shared.js";
import {
  KEY,
  requireModule,
  scriptHydration,
  startBindingHarness,
  type BindingHarness,
} from "./harness.js";

/**
 * An app signed in to one server, then to another, before its copy was ever
 * built. The command opens a store with no server for a local write, so only
 * a binding opened to reach a server can say which one a write was made for.
 */

let harness: BindingHarness | undefined;
let elsewhere: ScriptedServer | undefined;
let moved: BindingDevice | undefined;

afterEach(async () => {
  await moved?.close();
  moved = undefined;
  const unscripted = [...(elsewhere?.unmatchedRequests ?? [])];
  await elsewhere?.stop();
  elsewhere = undefined;
  await harness?.stop();
  harness = undefined;
  expect(
    unscripted,
    "the binding went to a door of the second server no answer was scripted for",
  ).toEqual([]);
});

describe("a write made before any hydration", () => {
  it("holds a write made before any hydration for another origin once the copy is first built from the one it now reaches", async () => {
    harness = await startBindingHarness("binding-origin-held");
    const { server, device } = harness;
    const first = await device.createItem({
      type: "core.note",
      properties: { title: "for the first", body: "first" },
    });
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    await device.close();

    elsewhere = await ScriptedServer.start();
    const other = "00000000-0000-7000-8000-0000000000fe";
    elsewhere.copyAnswer("GET", "/", () =>
      answers.root(Number(BUILT_FOR), other),
    );
    scriptHydration(elsewhere, { head: "10", instance: () => other });
    takeCreates(elsewhere);
    moved = await BindingDevice.start({
      module: requireModule(),
      store: device.store,
      url: elsewhere.url,
      key: KEY,
    });
    const second = await moved.createItem({
      type: "core.note",
      properties: { title: "for the second", body: "second" },
    });
    expect(second.ok, JSON.stringify(second)).toBe(true);
    if (!second.ok) return;
    const built = await moved.hydrate(["core.note"], "library");
    expect(built.ok, JSON.stringify(built)).toBe(true);

    const queue = await moved.queue();
    expect(
      queue.ok &&
        queue.value.map((write) => [
          write.id,
          write.verdict?.verdict ?? null,
          write.verdict?.reason ?? null,
        ]),
      "a write made for one server was left to go to the first instance another server built the copy from",
    ).toEqual([
      [first.value.id, "blocked", "instance_changed"],
      [second.value.id, null, null],
    ]);

    const drained = await moved.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    // The witness: the write made for the server now reached is sent.
    expect(createsSent(elsewhere)).toEqual([second.value.itemId]);
    expect(createsSent(server)).toEqual([]);
  });
});
