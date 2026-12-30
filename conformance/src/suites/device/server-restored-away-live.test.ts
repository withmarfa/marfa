import { afterEach, describe, expect, it } from "vitest";
import {
  ageLogPast,
  expired,
  note,
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";
import { advanceClock } from "../../../scripts/marfa-server.js";
import { DAY_MS, runJob } from "../../utils/moved-clock.js";

const SAME = ["core.note"];
const ANOTHER = ["core.note", "core.task"];

afterEach(() => {
  delete process.env.MARFA_TEST_FAULT;
});

function deviceClock(days: number): void {
  process.env.MARFA_TEST_FAULT = `clock-offset=${String(days * DAY_MS)}`;
}

async function offered(w: World): Promise<unknown[]> {
  return (await queue(w.device))
    .filter((write) => write.reason === "server_restored")
    .map((write) => {
      const sent = write.body as { properties?: Record<string, unknown> };
      return sent.properties?.body ?? sent.properties?.title;
    });
}

async function theirs(
  w: World,
  id: string,
  properties: Record<string, unknown>,
): Promise<void> {
  const { version } = (await w.client().getItem(id)).data.item;
  const edited = await w.client().updateItem(id, { version, properties });
  expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
}

async function binned(w: World, id: string): Promise<void> {
  expect((await w.client().deleteItem(id)).ok).toBe(true);
}

async function purged(w: World, id: string): Promise<void> {
  await binned(w, id);
  const gone = await w.client().purgeItem(id);
  expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
}

/** An edit of this device's own, answered. */
async function mine(w: World, id: string, body: string): Promise<void> {
  const { version } = value(await w.device.get(id));
  value(await w.device.update(id, { version, properties: { body } }));
  value(await w.device.drain());
}

/** A note of this device's own, answered. */
async function made(w: World, title: string): Promise<string> {
  const { item_id } = value(
    await w.device.create({
      type: "core.note",
      tier: "library",
      properties: { title },
    }),
  );
  value(await w.device.drain());
  return item_id ?? "";
}

async function filledAgain(w: World, types: string[]): Promise<void> {
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
  value(await w.device.hydrate(types, "library"));
  value(await w.device.catchUp());
}

// `ageLogPast` empties the server's log for good, so no fixture here can run twice on one server; each boots its own.
describe("a device whose cursor the server's log has aged past", () => {
  it.each([
    ["was away for longer than the log is kept", 0, 32],
    ["had its clock set back since", 60, 0],
  ] as const)(
    "offers back what a restore lost where it %s",
    async (_, last, back) => {
      const w = await world("away-long");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await mine(w, id, "mine");
      await made(w, "made here");
      deviceClock(last);
      const at = value(await w.device.catchUp()).cursor;
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await ageLogPast(w, image, at, AbortSignal.timeout(TIMEOUT));

      deviceClock(back);
      await filledAgain(w, SAME);

      expect((await offered(w)).sort()).toEqual(["made here", "mine"]);
    },
    TIMEOUT * 2,
  );

  it(
    "offers back an edit that a restore lost, where it fills another slice",
    async ({ signal }) => {
      const w = await world("aged-slice");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await mine(w, id, "mine");
      const at = value(await w.device.catchUp()).cursor;
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await theirs(w, id, { title: "two" });
      await ageLogPast(w, image, at, signal);

      value(await w.device.hydrate(ANOTHER, "library"));
      value(await w.device.catchUp());

      expect(await offered(w)).toEqual(["mine"]);
    },
    TIMEOUT * 2,
  );

  it.each([
    ["it catches up and fills the same slice", true, SAME],
    ["it catches up and fills another slice", true, ANOTHER],
    ["it fills another slice at once", false, ANOTHER],
  ])(
    "offers back nothing that others removed before the newest row still unchanged, where %s with no restore",
    async (_, catchesUp, types) => {
      const w = await world("away-no-restore");
      const thinned = await made(w, "edited often since");
      const swept = await made(w, "swept from the bin since");
      const gone = await made(w, "purged since");
      await made(w, "unchanged");
      // Nothing the server still holds unchanged is later than this one.
      const last = await made(w, "purged since, and written last");
      const at = value(await w.device.catchUp()).cursor;
      await purged(w, gone);
      await purged(w, last);
      await binned(w, swept);
      for (let n = 0; n < 4; n += 1)
        await theirs(w, thinned, { title: `theirs ${String(n)}` });
      await advanceClock(w.original.stateDir, 70 * DAY_MS);
      const signal = AbortSignal.timeout(TIMEOUT);
      await runJob(w.original, "trash-purge", signal);
      await runJob(w.original, "version-thinning", signal);
      expect((await w.client().getItem(swept)).status).toBe(404);
      const history = (await w.client().getVersions(thinned)).data.data;
      expect(history.map((one) => one.version)).not.toContain(1);
      await ageLogPast(w, w.original.stateDir, at, signal);

      deviceClock(70);
      if (catchesUp)
        expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(types, "library"));

      expect(await offered(w)).toEqual(["purged since, and written last"]);
    },
    TIMEOUT * 2,
  );

  it.each(["edited", "put in the bin"])(
    "offers back nothing that others removed before a note of its own that they only %s since, with no restore",
    async (since) => {
      const w = await world("away-triaged");
      await made(w, "unchanged");
      const gone = await made(w, "purged since");
      const kept = await made(w, "dealt with since");
      const at = value(await w.device.catchUp()).cursor;
      await purged(w, gone);
      if (since === "edited") await theirs(w, kept, { title: "theirs" });
      else await binned(w, kept);
      const signal = AbortSignal.timeout(TIMEOUT);
      await ageLogPast(w, w.original.stateDir, at, signal);

      deviceClock(40);
      await filledAgain(w, SAME);

      expect(await offered(w)).toEqual([]);
    },
    TIMEOUT * 2,
  );

  it.each([
    ["the server answered this device's own write", false],
    ["a stream that compared nothing brought another client's", true],
  ])(
    "offers back a note a restore lost where %s after the restore",
    async (_, streamed) => {
      const w = await world("away-later-row");
      const { id } = await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await made(w, "made here");
      let at = value(await w.device.catchUp()).cursor;
      await w.restore(image);
      await theirs(w, id, { title: "one" });
      await theirs(w, id, { title: "two" });
      await note(w.client(), "made after the restore");
      if (streamed) {
        w.unprovenAt(at);
        at = value(await w.device.catchUp()).cursor;
      } else {
        await made(w, "made here after the restore");
      }
      await ageLogPast(w, image, at, AbortSignal.timeout(TIMEOUT));

      await filledAgain(w, SAME);

      expect(await offered(w)).toEqual(["made here"]);
    },
    TIMEOUT * 2,
  );

  it(
    "offers back a note a restore lost where a stream cut before its head brought another client's after the restore",
    async () => {
      const w = await world("away-cut-stream");
      await note(w.client(), "first");
      value(await w.device.catchUp());
      const image = await w.image();
      await made(w, "made here");
      await w.restore(image);
      await note(w.client(), "made after the restore");
      await note(w.client(), "at the head");
      // The copy takes the first note, and not the check at the log's head.
      w.cutStreams(1);
      expect((await w.device.catchUp()).ok).toBe(false);
      w.cutStreams(undefined);
      const at = value(await w.device.status()).event_cursor ?? "";
      await ageLogPast(w, image, at, AbortSignal.timeout(TIMEOUT));

      await filledAgain(w, SAME);

      expect(await offered(w)).toEqual(["made here"]);
    },
    TIMEOUT * 2,
  );
});
