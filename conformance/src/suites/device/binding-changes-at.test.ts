import { afterEach, describe, expect, it } from "vitest";
import { typeCatalog } from "../../device/marfa-answers.js";
import { bindingHarness, type Followed } from "./binding.shared.js";

/** No command asks when an answer next changes; an app that keeps a list open does. */

let harness: Followed | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

const VIEW = "01a1d26e-1532-70bc-9d15-1c2ae5645708";

describe("when an answer next changes by date alone", () => {
  it("answers the next start of a day in the zone for a filter and a view that hold a relative date, and nothing for one that holds none", async () => {
    harness = await bindingHarness("binding-changes-at", {
      hydrate: false,
      catalog: typeCatalog([{ id: "system.view", version: 0, fields: {} }]),
      items: {
        "system.view": [
          {
            item: {
              id: VIEW,
              type: "system.view",
              properties: {
                title: "Due",
                query: { filter: "properties.due_at lte today" },
              },
            },
          },
        ],
      },
    });
    const { device } = harness;
    const hydration = await device.hydrate(["core.note", "system.view"], "all");
    expect(hydration.ok, JSON.stringify(hydration)).toBe(true);
    const at = async (now: string): Promise<void> => {
      await device.fault(
        `clock-offset=${String(Date.parse(now) - Date.now())}`,
      );
    };
    const next = async (
      method: "filterChangesAt" | "viewChangesAt",
      named: string,
      zone: string,
    ): Promise<string | null> => {
      const answer = await device.call<string | null>(method, named, zone);
      expect(answer.ok, JSON.stringify(answer)).toBe(true);
      return answer.ok ? answer.value : null;
    };
    for (const [now, zone, then] of [
      ["2031-03-29T12:00:00Z", "Europe/London", "2031-03-30T00:00:00.000Z"],
      ["2031-03-30T12:00:00Z", "Europe/London", "2031-03-30T23:00:00.000Z"],
      ["2031-04-24T12:00:00Z", "Africa/Cairo", "2031-04-24T22:00:00.000Z"],
      ["2031-10-26T12:00:00Z", "Europe/London", "2031-10-27T00:00:00.000Z"],
      ["2031-12-31T12:00:00Z", "Asia/Kathmandu", "2031-12-31T18:15:00.000Z"],
      ["2031-12-31T12:00:00Z", "America/New_York", "2032-01-01T05:00:00.000Z"],
    ] as const) {
      await at(now);
      for (const filter of [
        "properties.due_at eq today",
        'tags exists OR (updated_at in ["2031-01-01", this_year-1])',
      ]) {
        expect(
          await next("filterChangesAt", filter, zone),
          `${filter} ${now}`,
        ).toBe(then);
      }
      expect(await next("viewChangesAt", VIEW, zone), now).toBe(then);
    }
    expect(
      await next("filterChangesAt", 'updated_at gt "2031-01-01"', "UTC"),
    ).toBeNull();
    const refused = await device.call(
      "filterChangesAt",
      "tags exists",
      "Mars/Olympus",
    );
    expect(refused.ok).toBe(false);
    if (!refused.ok) expect(refused.refusal.code).toBe("invalid");
  });
});
