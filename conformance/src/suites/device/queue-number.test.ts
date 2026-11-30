import { afterEach, describe, expect, it } from "vitest";
import { answers, wireItem } from "../../device/marfa-answers.js";
import type { DeviceUnderTest, QueuedWrite } from "../../device/protocol.js";
import type { RecordedRequest } from "../../device/scripted-server.js";
import {
  damageTable,
  hydratedHarness,
  scriptWrites,
  type Harness,
} from "./harness.js";

/**
 * "Which writes were queued before this answer?"
 *
 * A caller that lays its own changes over what the server answered has to
 * know which of its writes the answer already saw. The times on a write say
 * so only while the clock runs forward. The queue's own number says so
 * whatever the clock does, as long as no number is given twice.
 */

let harness: Harness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

const AN_HOUR_BACK = `clock-offset=${-60 * 60_000}`;

/** Every create and the read that settles it answered as the server would. */
function answerEveryCreate(harness: Harness): void {
  const id = (request: RecordedRequest): string =>
    (JSON.parse(request.body) as { id: string }).id;
  scriptWrites(harness.server, {
    create: [(request) => answers.created(wireItem({ id: id(request) }))],
    read: [
      (request) =>
        answers.updated(
          wireItem({ id: request.pathname.split("/").at(-1) ?? "" }),
        ),
    ],
  });
}

async function note(
  device: DeviceUnderTest,
  title: string,
): Promise<QueuedWrite> {
  const queued = await device.create({
    type: "core.note",
    properties: { title, body: title },
  });
  expect(queued.ok, JSON.stringify(queued)).toBe(true);
  if (!queued.ok) throw new Error("unreachable: the assertion above threw");
  return queued.value;
}

async function queueOf(device: DeviceUnderTest): Promise<QueuedWrite[]> {
  const queued = await device.queue();
  expect(queued.ok, JSON.stringify(queued)).toBe(true);
  if (!queued.ok) throw new Error("unreachable: the assertion above threw");
  return queued.value;
}

async function found(
  device: DeviceUnderTest,
  id: string,
): Promise<QueuedWrite> {
  const write = (await queueOf(device)).find((write) => write.id === id);
  expect(write, `the queue no longer holds ${id}`).toBeDefined();
  return write!;
}

/** Drains, then clears every answered write, so the queue holds none. */
async function answerAndClear(device: DeviceUnderTest): Promise<void> {
  expect((await device.drain()).ok).toBe(true);
  expect(
    (await queueOf(device)).every((write) => write.verdict !== null),
    "a write was left unanswered, so the clear below leaves it",
  ).toBe(true);
  expect((await device.forget()).ok).toBe(true);
  expect(
    await queueOf(device),
    "the queue still holds a write, so a number below can only rise",
  ).toEqual([]);
}

async function withClock<T>(fault: string, run: () => Promise<T>): Promise<T> {
  process.env.MARFA_TEST_FAULT = fault;
  try {
    return await run();
  } finally {
    delete process.env.MARFA_TEST_FAULT;
  }
}

describe("the queue numbers its writes", () => {
  it("numbers each write above every write the store queued before, across a clear, a restart and a hydration", async () => {
    harness = await hydratedHarness("queue-number-rises");
    answerEveryCreate(harness);
    let device: DeviceUnderTest = harness.device;

    const first = await note(device, "first");
    const second = await note(device, "second");
    expect(
      second.seq,
      "a write queued later has a number no higher than one queued before it",
    ).toBeGreaterThan(first.seq);
    await answerAndClear(device);

    const afterClear = await note(device, "after a clear");
    expect(
      afterClear.seq,
      "a write queued once the queue was cleared took a number a cleared write had, so a caller holding that number reads it as the earlier write",
    ).toBeGreaterThan(second.seq);
    await answerAndClear(device);

    device = harness.device.reopen();
    const afterRestart = await note(device, "after a restart");
    expect(
      afterRestart.seq,
      "a write queued after a restart took a number a write before it had",
    ).toBeGreaterThan(afterClear.seq);
    await answerAndClear(device);

    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const afterHydration = await note(device, "after a hydration");
    expect(
      afterHydration.seq,
      "a write queued after a hydration took a number a write before it had",
    ).toBeGreaterThan(afterRestart.seq);
  });

  it("records with each answer the highest number the store had given, so a write queued after it numbers higher whatever the clock says", async () => {
    harness = await hydratedHarness("queue-number-answer");
    answerEveryCreate(harness);
    const { device } = harness;
    const first = await note(device, "first");
    const second = await note(device, "second");
    expect(first.answered_after_seq).toBeNull();
    expect((await device.drain()).ok).toBe(true);

    const answered = await found(device, first.id);
    expect(answered.verdict).not.toBeNull();
    expect(
      answered.answered_after_seq,
      "the answer did not record the highest number given when it was stored, though the second write was queued before it",
    ).toBe(second.seq);

    const later = await withClock(AN_HOUR_BACK, () => note(device, "later"));
    // The witness: by the times alone, the later write was queued before
    // the answer.
    expect(
      Date.parse(later.queued_at),
      "the clock set back did not put the later write's time before the answer's, so nothing below tells the number from the time",
    ).toBeLessThan(Date.parse(answered.answered_at ?? ""));
    expect(
      later.seq,
      "a write queued after the answer numbers no higher than the answer recorded, so a caller reads it as one the answer saw",
    ).toBeGreaterThan(answered.answered_after_seq ?? Infinity);
    expect((await found(device, later.id)).answered_after_seq).toBeNull();
  });

  it("numbers a write queued after a damaged store is set aside above every write the damaged store gave, cleared ones included", async () => {
    harness = await hydratedHarness("queue-number-set-aside");
    answerEveryCreate(harness);
    const { device } = harness;
    const kept = await note(device, "kept");
    const cleared = await note(device, "cleared");
    expect((await device.drain()).ok).toBe(true);
    const answered = await found(device, kept.id);
    expect((await device.forget([cleared.id])).ok).toBe(true);
    expect((await queueOf(device)).map((write) => write.id)).toEqual([kept.id]);

    damageTable(device.store, "items");
    const done = await device.setAside();
    expect(done.ok, JSON.stringify(done)).toBe(true);
    if (!done.ok) return;
    const carried = await found(device, kept.id);
    expect(
      [carried.seq, carried.answered_after_seq],
      "the carried write lost its number or the number its answer recorded",
    ).toEqual([answered.seq, answered.answered_after_seq]);

    expect((await device.hydrate(["core.note"], "library")).ok).toBe(true);
    const after = await note(device, "after the set-aside");
    expect(
      after.seq,
      "a write queued in the new store took the number of a write the damaged store had cleared",
    ).toBeGreaterThan(cleared.seq);
  });
});
