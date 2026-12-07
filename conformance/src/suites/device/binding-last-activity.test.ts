import { afterEach, describe, expect, it } from "vitest";
import {
  copyItemEvent,
  copyReplay,
  wireItem,
} from "../../device/marfa-answers.js";
import { bindingHarness, type Followed } from "./binding.shared.js";

// A scripted server, because a live one gives an item at the held version with an earlier last_activity_at only when a read and a row batch cross.

const ID = "01a00000-0000-7000-8000-0000000000c1";
const AT = "2026-09-18T00:00:00.000Z";
const BETWEEN = "2026-09-19T00:00:00.000Z";
const LATER = "2026-09-20T00:00:00.000Z";

let harness: Followed | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

async function holding(label: string): Promise<Followed> {
  harness = await bindingHarness(label, {
    items: {
      "core.note": [
        {
          item: {
            id: ID,
            version: 3,
            properties: { title: "held", body: "" },
            updated_at: AT,
            last_activity_at: LATER,
          },
        },
      ],
    },
  });
  return harness;
}

async function held(
  device: Followed["device"],
): Promise<{ title: unknown; lastActivityAt: string; version: number }> {
  const read = await device.get(ID);
  expect(read.ok, JSON.stringify(read)).toBe(true);
  if (!read.ok || read.value === null) throw new Error("the item is not held");
  return {
    title: read.value.properties.title,
    lastActivityAt: read.value.lastActivityAt,
    version: read.value.version,
  };
}

describe("the last_activity_at a device holds from the server", () => {
  it("keeps the later last_activity_at when it takes an item at the version it holds", async () => {
    const { device, events } = await holding("binding-last-activity-same");
    expect(await held(device)).toEqual({
      title: "held",
      lastActivityAt: LATER,
      version: 3,
    });
    events.set(
      copyReplay("11", [
        copyItemEvent(
          "11",
          "item.updated",
          wireItem({
            id: ID,
            version: 3,
            properties: { title: "taken", body: "" },
            updated_at: AT,
            last_activity_at: AT,
          }),
        ),
      ]),
    );
    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    // The witness: the title shows the device took the item the event gave.
    expect(await held(device)).toEqual({
      title: "taken",
      lastActivityAt: LATER,
      version: 3,
    });
  });

  it("holds the last_activity_at the server gave with an item at a later version, though earlier than the one it held", async () => {
    const { device, events } = await holding("binding-last-activity-later");
    events.set(
      copyReplay("11", [
        copyItemEvent(
          "11",
          "item.updated",
          wireItem({
            id: ID,
            version: 4,
            properties: { title: "taken", body: "" },
            updated_at: BETWEEN,
            last_activity_at: BETWEEN,
          }),
        ),
      ]),
    );
    const caught = await device.catchUp();
    expect(caught.ok, JSON.stringify(caught)).toBe(true);
    expect(await held(device)).toEqual({
      title: "taken",
      lastActivityAt: BETWEEN,
      version: 4,
    });
  });
});
