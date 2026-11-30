import { DatabaseSync } from "node:sqlite";
import { afterEach, expect, it } from "vitest";
import {
  answers,
  refusal,
  SCRIPTED_INSTANCE,
} from "../../device/marfa-answers.js";
import type { Outcome } from "../../device/protocol.js";
import { BUILT_FOR } from "../../device/scripted-server.js";
import {
  scriptHydration,
  scriptWrites,
  startHarness,
  type Harness,
} from "./harness.js";

let harness: Harness | undefined;

afterEach(async () => {
  await harness?.stop();
});

function value<T>(outcome: Outcome<T>): T {
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

it("releases only the named write still blocked for the expected reason after hydration", async () => {
  harness = await startHarness("conditional-release");
  const { server, device } = harness;
  let instance = SCRIPTED_INSTANCE;
  server.copyAnswer("GET", "/", () =>
    answers.root(Number(BUILT_FOR), instance),
  );
  scriptHydration(server, { head: "10", instance: () => instance });
  scriptWrites(server, {
    create: [refusal(422, "idempotency_key_reused", "spent")],
  });
  const hydrate = async () =>
    value(await device.hydrate(["core.note"], "library"));
  const create = async (title: string) =>
    value(
      await device.create({
        type: "core.note",
        properties: { title, body: title },
      }),
    );
  await hydrate();
  const stale = await create("before hydration");
  value(await device.drain());
  const [selected] = value(await device.queue());
  expect(selected).toMatchObject({
    id: stale.id,
    verdict: "blocked",
    reason: "key_spent",
  });

  instance = "00000000-0000-7000-8000-0000000000ff";
  await hydrate();
  const matching = await create("after hydration");
  const other = await create("another spent key");
  value(await device.drain());
  const before = value(await device.queue());
  expect(before.map((row) => [row.id, row.reason])).toEqual([
    [stale.id, "instance_changed"],
    [matching.id, "key_spent"],
    [other.id, "key_spent"],
  ]);
  const copy = value(await device.get(stale.item_id!));
  const release = async (id: string) =>
    value(await device.release({ id, reason: "key_spent" }));
  expect(await release(stale.id)).toBe(0);
  expect(await release("00000000-0000-7000-8000-0000000000ee")).toBe(0);
  expect(value(await device.queue())).toEqual(before);
  expect(value(await device.get(stale.item_id!))).toEqual(copy);

  expect(await release(matching.id)).toBe(1);
  const after = value(await device.queue());
  expect(after[1]).toMatchObject({
    id: matching.id,
    verdict: null,
    reason: null,
  });
  expect(after[1]?.idempotency_key).not.toBe(before[1]?.idempotency_key);
  expect([after[0], after[2]]).toEqual([before[0], before[2]]);
  expect(await release(matching.id)).toBe(0);
  expect(value(await device.queue())).toEqual(after);
});

it("reports a missing write or a different reason even when another queued payload is unreadable", async () => {
  harness = await startHarness("conditional-release-unreadable-peer");
  const { device, server } = harness;
  scriptHydration(server, { head: "10" });
  value(await device.hydrate(["core.note"], "library"));
  scriptWrites(server, {
    create: [refusal(422, "idempotency_key_reused", "spent")],
  });
  const create = async (title: string) =>
    value(await device.create({ type: "core.note", properties: { title } }));
  const selected = await create("selected");
  const peer = await create("unreadable peer");
  value(await device.drain());
  const db = new DatabaseSync(device.store);
  try {
    db.prepare("UPDATE queue SET payload = ? WHERE id = ?").run("{", peer.id);
    const rows = db.prepare("SELECT * FROM queue ORDER BY queued_seq");
    const before = rows.all();
    expect((await device.queue()).ok).toBe(false);
    const missing = "00000000-0000-7000-8000-0000000000ee";
    expect(
      value(await device.release({ id: missing, reason: "key_spent" })),
    ).toBe(0);
    const releaseSelected = async () =>
      value(
        await device.text([
          "release",
          selected.id,
          "--reason",
          "record_unread",
        ]),
      );
    expect(await releaseSelected()).toContain(
      `nothing released for ${selected.id} with reason record_unread`,
    );
    expect(rows.all()).toEqual(before);
    db.prepare(
      "UPDATE queue SET reason = 'record_unread', made_for = ? WHERE id = ?",
    ).run("00000000-0000-7000-8000-0000000000ff", selected.id);
    expect(await releaseSelected()).toContain(
      "1 write(s) held blocked instance_changed instead",
    );
  } finally {
    db.close();
  }
});
