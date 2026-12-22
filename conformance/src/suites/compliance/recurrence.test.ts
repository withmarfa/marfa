import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  cleanup,
  getOwnerClient,
} from "../../utils/setup.js";
import { itemsArchive } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
} from "../../utils/fresh-server.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "recurrence",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

// Assertions select their own items because expansion reads every stored rule.

async function event(properties: Record<string, unknown>): Promise<string> {
  const r = await client.createItem({
    type: "core.event",
    source: ctx.source,
    properties: { title: `recurrence ${ctx.runId}`, ...properties },
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

interface Row {
  starts_at: string;
  ends_at?: string;
  series_id?: string;
  replaces?: string;
  item: { id: string };
}

async function window(from: string, to: string): Promise<Row[]> {
  const r = await client.listOccurrences({ from, to });
  expect(r.status, JSON.stringify(r.error)).toBe(200);
  return r.data.data as Row[];
}

async function startsOf(
  id: string,
  from: string,
  to: string,
): Promise<string[]> {
  return (await window(from, to))
    .filter((o) => o.item.id === id)
    .map((o) => o.starts_at);
}

function fields(details: Record<string, unknown> | undefined): string[] {
  const errors = (details?.errors ?? []) as { path: string }[];
  return errors.map((e) => e.path);
}

describe("a recurring series", () => {
  it("counts its own start as the first occurrence and carries its length to each", async () => {
    const id = await event({
      starts_at: "2041-03-28T09:00:00.000Z",
      ends_at: "2041-03-28T09:45:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=3"],
    });
    const rows = (
      await window("2041-03-27T00:00:00Z", "2041-04-30T00:00:00Z")
    ).filter((o) => o.item.id === id);
    expect(rows.map((o) => [o.starts_at, o.ends_at, o.series_id])).toEqual([
      ["2041-03-28T09:00:00.000Z", "2041-03-28T09:45:00.000Z", id],
      ["2041-04-02T09:00:00.000Z", "2041-04-02T09:45:00.000Z", id],
      ["2041-04-09T09:00:00.000Z", "2041-04-09T09:45:00.000Z", id],
    ]);
  });

  it("gives an occurrence no end when its series states neither an end nor a duration", async () => {
    const id = await event({
      starts_at: "2041-05-14T09:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"],
    });
    const rows = (
      await window("2041-05-13T00:00:00Z", "2041-05-30T00:00:00Z")
    ).filter((o) => o.item.id === id);
    expect(rows.map((o) => o.starts_at)).toEqual([
      "2041-05-14T09:00:00.000Z",
      "2041-05-21T09:00:00.000Z",
    ]);
    expect(rows.map((o) => o.ends_at)).toEqual([undefined, undefined]);
  });

  it("takes its length from its end rather than its duration when it states both", async () => {
    const id = await event({
      starts_at: "2041-05-21T09:00:00.000Z",
      ends_at: "2041-05-21T09:30:00.000Z",
      duration: 7200,
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"],
    });
    const rows = (
      await window("2041-05-20T00:00:00Z", "2041-06-03T00:00:00Z")
    ).filter((o) => o.item.id === id);
    expect(rows.map((o) => o.ends_at)).toEqual([
      "2041-05-21T09:30:00.000Z",
      "2041-05-28T09:30:00.000Z",
    ]);
  });

  it("advances a series with no timezone in UTC across a clock change", async () => {
    // Berlin changes clocks on 31 March 2041; a series that names no zone
    // does not follow it, and the offset its start was written with is only
    // a spelling of the instant.
    const id = await event({
      starts_at: "2041-03-26T09:00:00+01:00",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"],
    });
    expect(
      await startsOf(id, "2041-03-20T00:00:00Z", "2041-04-10T00:00:00Z"),
    ).toEqual(["2041-03-26T08:00:00.000Z", "2041-04-02T08:00:00.000Z"]);
  });

  it("keeps its local hour across a clock change in its zone", async () => {
    const id = await event({
      starts_at: "2041-03-26T09:00:00+01:00",
      timezone: "Europe/Berlin",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"],
    });
    expect(
      await startsOf(id, "2041-03-20T00:00:00Z", "2041-04-10T00:00:00Z"),
    ).toEqual(["2041-03-26T08:00:00.000Z", "2041-04-02T07:00:00.000Z"]);
  });

  it("takes its length from duration when it states no end", async () => {
    const id = await event({
      starts_at: "2041-05-07T09:00:00.000Z",
      duration: 5400,
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=1"],
    });
    const rows = (
      await window("2041-05-06T00:00:00Z", "2041-05-08T00:00:00Z")
    ).filter((o) => o.item.id === id);
    expect(rows.map((o) => o.ends_at)).toEqual(["2041-05-07T10:30:00.000Z"]);
  });
});

describe("a value carrying its own instant", () => {
  it.each([
    // East of UTC, the third meeting is the UNTIL's own instant.
    ["Europe/London", "2041-06-04T08:00:00.000Z", "20410618T080000Z", 3],
    ["Asia/Tokyo", "2041-06-04T00:00:00.000Z", "20410618T000000Z", 3],
    // West of UTC, a second before the third meeting ends it at two.
    ["America/New_York", "2041-06-04T13:00:00.000Z", "20410618T125959Z", 2],
  ])(
    "ends a series at a UTC UNTIL's instant in %s",
    async (zone, start, until, count) => {
      const id = await event({
        starts_at: start,
        timezone: zone,
        recurrence: [`RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=${until}`],
      });
      expect(
        await startsOf(id, "2041-06-01T00:00:00Z", "2041-07-01T00:00:00Z"),
      ).toHaveLength(count);
    },
  );

  it("applies an EXDATE and an RDATE at their instants, in UTC or another zone", async () => {
    // Tuesdays at 09:00 in London; the 11th removed in UTC, the 18th removed
    // as New York reads it, and the 6th added as Tokyo reads it.
    const id = await event({
      starts_at: "2041-06-04T09:00:00+01:00",
      timezone: "Europe/London",
      recurrence: [
        "RRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=3",
        "EXDATE:20410611T080000Z",
        "EXDATE;TZID=America/New_York:20410618T040000",
        "RDATE;TZID=Asia/Tokyo:20410606T170000",
      ],
    });
    expect(
      await startsOf(id, "2041-06-01T00:00:00Z", "2041-07-01T00:00:00Z"),
    ).toEqual(["2041-06-04T08:00:00.000Z", "2041-06-06T08:00:00.000Z"]);
  });
});

describe("a value carrying no zone of its own", () => {
  // Tuesdays at 09:00 in Berlin from 26 March 2041: 08:00Z before the clock
  // change of 31 March and 07:00Z after it.
  const berlin = {
    starts_at: "2041-03-26T09:00:00+01:00",
    timezone: "Europe/Berlin",
  };
  const rule = "RRULE:FREQ=WEEKLY;BYDAY=TU";

  it("reads an RDATE in UTC at the instant it names", async () => {
    const id = await event({
      ...berlin,
      recurrence: [`${rule};COUNT=2`, "RDATE:20410329T150000Z"],
    });
    expect(
      await startsOf(id, "2041-03-20T00:00:00Z", "2041-04-10T00:00:00Z"),
    ).toEqual([
      "2041-03-26T08:00:00.000Z",
      "2041-03-29T15:00:00.000Z",
      "2041-04-02T07:00:00.000Z",
    ]);
  });

  it("reads an EXDATE and an RDATE with no zone in the series' zone", async () => {
    // Read as UTC, 09:00 on 2 April would miss the occurrence at 07:00Z and
    // 15:00 on 3 April would land two hours late.
    const id = await event({
      ...berlin,
      recurrence: [
        `${rule};COUNT=3`,
        "EXDATE:20410402T090000",
        "RDATE:20410403T150000",
      ],
    });
    expect(
      await startsOf(id, "2041-03-20T00:00:00Z", "2041-04-20T00:00:00Z"),
    ).toEqual([
      "2041-03-26T08:00:00.000Z",
      "2041-04-03T13:00:00.000Z",
      "2041-04-09T07:00:00.000Z",
    ]);
  });

  it("ends a series at an UNTIL with no zone, read in the series' zone", async () => {
    const until = async (value: string) => {
      const id = await event({
        ...berlin,
        recurrence: [`${rule};UNTIL=${value}`],
      });
      return startsOf(id, "2041-03-20T00:00:00Z", "2041-04-20T00:00:00Z");
    };
    // The third meeting is 09:00 in Berlin on 9 April, 07:00Z. Read as UTC,
    // the second's UNTIL would still let it through.
    expect(await until("20410409T090000")).toHaveLength(3);
    expect(await until("20410409T085959")).toHaveLength(2);
  });

  it("removes the occurrence on the day a date-only EXDATE names, in the series' zone", async () => {
    // 08:00 in Tokyo is 23:00Z the day before, so the local 6 June is the
    // occurrence on 5 June in UTC.
    const id = await event({
      starts_at: "2041-06-04T08:00:00+09:00",
      timezone: "Asia/Tokyo",
      recurrence: ["RRULE:FREQ=DAILY;COUNT=5", "EXDATE;VALUE=DATE:20410606"],
    });
    expect(
      await startsOf(id, "2041-06-01T00:00:00Z", "2041-06-20T00:00:00Z"),
    ).toEqual([
      "2041-06-03T23:00:00.000Z",
      "2041-06-04T23:00:00.000Z",
      "2041-06-06T23:00:00.000Z",
      "2041-06-07T23:00:00.000Z",
    ]);
  });

  it("adds the occurrence at the series' own time of day on the day a date-only RDATE names", async () => {
    const id = await event({
      starts_at: "2041-06-04T08:00:00+09:00",
      timezone: "Asia/Tokyo",
      recurrence: ["RRULE:FREQ=DAILY;COUNT=2", "RDATE;VALUE=DATE:20410610"],
    });
    expect(
      await startsOf(id, "2041-06-01T00:00:00Z", "2041-06-20T00:00:00Z"),
    ).toEqual([
      "2041-06-03T23:00:00.000Z",
      "2041-06-04T23:00:00.000Z",
      "2041-06-09T23:00:00.000Z",
    ]);
  });
});

describe("a local time a clock change skips or repeats", () => {
  it.each([
    // 01:30 does not exist in London on 31 March 2041: read with the offset
    // before the gap, it is 02:30 BST.
    [
      "Europe/London",
      "2041-03-30T01:30:00.000Z",
      [
        "2041-03-30T01:30:00.000Z",
        "2041-03-31T01:30:00.000Z",
        "2041-04-01T00:30:00.000Z",
      ],
    ],
    // 02:30 does not exist in New York on 10 March 2041: 03:30 EDT.
    [
      "America/New_York",
      "2041-03-09T07:30:00.000Z",
      [
        "2041-03-09T07:30:00.000Z",
        "2041-03-10T07:30:00.000Z",
        "2041-03-11T06:30:00.000Z",
      ],
    ],
  ])(
    "moves a skipped time later by the gap in %s",
    async (zone, start, want) => {
      const id = await event({
        starts_at: start,
        timezone: zone,
        recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
      });
      expect(
        await startsOf(id, "2041-03-01T00:00:00Z", "2041-04-10T00:00:00Z"),
      ).toEqual(want);
    },
  );

  it.each([
    // 01:30 happens twice in London on 27 October 2041; the first is BST.
    [
      "Europe/London",
      "2041-10-26T00:30:00.000Z",
      ["2041-10-26T00:30:00.000Z", "2041-10-27T00:30:00.000Z"],
    ],
    // 01:30 happens twice in New York on 3 November 2041; the first is EDT.
    [
      "America/New_York",
      "2041-11-02T05:30:00.000Z",
      ["2041-11-02T05:30:00.000Z", "2041-11-03T05:30:00.000Z"],
    ],
  ])("takes the first of a repeated time in %s", async (zone, start, want) => {
    const id = await event({
      starts_at: start,
      timezone: zone,
      recurrence: ["RRULE:FREQ=DAILY;COUNT=2"],
    });
    expect(
      await startsOf(id, "2041-10-20T00:00:00Z", "2041-11-10T00:00:00Z"),
    ).toEqual(want);
  });
});

describe("a whole-day series", () => {
  it("spans whole local days across a clock change", async () => {
    // Sundays in Berlin; the second is 31 March 2041, a 23-hour day.
    const id = await event({
      starts_at: "2041-03-24",
      ends_at: "2041-03-25",
      all_day: true,
      timezone: "Europe/Berlin",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"],
    });
    const rows = (
      await window("2041-03-20T00:00:00Z", "2041-04-10T00:00:00Z")
    ).filter((o) => o.item.id === id);
    expect(rows.map((o) => [o.starts_at, o.ends_at])).toEqual([
      ["2041-03-23T23:00:00.000Z", "2041-03-24T23:00:00.000Z"],
      ["2041-03-30T23:00:00.000Z", "2041-03-31T22:00:00.000Z"],
    ]);
  });

  it("refuses a rule that repeats by hours, minutes or seconds, and takes one that repeats by days", async () => {
    const create = (extra: Record<string, unknown>, rule: string) =>
      client.createItem({
        type: "core.event",
        source: ctx.source,
        properties: {
          title: `whole-day rule ${ctx.runId}`,
          starts_at: "2041-03-24",
          timezone: "Europe/Berlin",
          recurrence: [rule],
          ...extra,
        },
      });
    for (const rule of [
      "RRULE:FREQ=HOURLY;COUNT=3",
      "RRULE:FREQ=MINUTELY;COUNT=3",
      "RRULE:FREQ=SECONDLY;COUNT=3",
      "RRULE:FREQ=DAILY;BYHOUR=9;COUNT=3",
      "RRULE:FREQ=DAILY;BYMINUTE=30;COUNT=3",
      "RRULE:FREQ=DAILY;BYSECOND=15;COUNT=3",
    ]) {
      // The witness for each: the same rule on an event that is not whole-day
      // is taken, so the whole-day flag is what the refusal is for.
      const timed = await create({ all_day: false }, rule);
      expect(timed.status, `${rule}: ${JSON.stringify(timed.error)}`).toBe(201);
      trackItem(ctx, timed.data.item.id);

      const refused = await create({ all_day: true }, rule);
      expect(refused.status, rule).toBe(400);
      expect(refused.error?.error.code, rule).toBe("invalid_properties");
      expect(fields(refused.error?.error.details), rule).toEqual([
        "/properties/recurrence",
      ]);
    }
    const daily = await create({ all_day: true }, "RRULE:FREQ=DAILY;COUNT=3");
    expect(daily.status, JSON.stringify(daily.error)).toBe(201);
    trackItem(ctx, daily.data.item.id);
  });
});

describe("a whole-day event, single or repeating", () => {
  // Berlin is an hour east of UTC in January, so 15 January there runs from
  // 23:00Z on the 14th to 23:00Z on the 15th.
  const day = { all_day: true, starts_at: "2046-01-15" };
  const berlin = { ...day, timezone: "Europe/Berlin" };
  const repeating = { recurrence: ["RRULE:FREQ=WEEKLY;COUNT=2"] };

  async function span(
    id: string,
    from: string,
    to: string,
  ): Promise<string[][]> {
    return (await window(from, to))
      .filter((o) => o.item.id === id)
      .slice(0, 1)
      .map((o) => [o.starts_at, o.ends_at ?? ""]);
  }

  it("places a whole-day event by its zone's midnights, single or repeating", async () => {
    const single = await event(berlin);
    const series = await event({ ...berlin, ...repeating });
    const midnights = [
      ["2046-01-14T23:00:00.000Z", "2046-01-15T23:00:00.000Z"],
    ];
    for (const id of [single, series]) {
      expect(
        await span(id, "2046-01-14T12:00:00Z", "2046-01-17T00:00:00Z"),
      ).toEqual(midnights);
      // Both windows touch the day only at the zone's midnights: a UTC-midnight
      // reading leaves the event out of the first and puts it in the second.
      expect(
        await span(id, "2046-01-14T22:30:00Z", "2046-01-14T23:30:00Z"),
      ).toEqual(midnights);
      expect(
        await span(id, "2046-01-15T23:00:00Z", "2046-01-16T00:30:00Z"),
      ).toEqual([]);
    }
  });

  it("places a whole-day event in UTC when it names no zone", async () => {
    const single = await event(day);
    const series = await event({ ...day, ...repeating });
    for (const id of [single, series]) {
      expect(
        await span(id, "2046-01-14T12:00:00Z", "2046-01-17T00:00:00Z"),
      ).toEqual([["2046-01-15T00:00:00.000Z", "2046-01-16T00:00:00.000Z"]]);
    }
  });

  async function bothPlaced(
    properties: Record<string, unknown>,
  ): Promise<string[][][]> {
    const single = await event(properties);
    const series = await event({ ...properties, ...repeating });
    const out: string[][][] = [];
    for (const id of [single, series]) {
      out.push(await span(id, "2046-02-01T00:00:00Z", "2046-04-30T00:00:00Z"));
    }
    return out;
  }

  it("places a whole-day event named by an instant on the day it falls on in its zone", async () => {
    // Each instant is a different calendar day in its zone than in UTC, so a
    // reading by the UTC day or by the offset it was written with places the
    // day elsewhere.
    for (const [zone, startsAt, from, to] of [
      [
        "America/New_York",
        "2046-02-11T02:00:00.000Z",
        "2046-02-10T05:00:00.000Z",
        "2046-02-11T05:00:00.000Z",
      ],
      [
        "Asia/Tokyo",
        "2046-02-10T20:00:00.000Z",
        "2046-02-10T15:00:00.000Z",
        "2046-02-11T15:00:00.000Z",
      ],
      [
        undefined,
        "2046-02-11T01:30:00+02:00",
        "2046-02-10T00:00:00.000Z",
        "2046-02-11T00:00:00.000Z",
      ],
    ] as const) {
      const placed = await bothPlaced({
        all_day: true,
        starts_at: startsAt,
        ...(zone === undefined ? {} : { timezone: zone }),
      });
      expect(placed, `${String(zone)}`).toEqual([[[from, to]], [[from, to]]]);
    }
  });

  it("ends a whole-day event at midnight of the day its end names", async () => {
    const midnights = [
      ["2046-03-09T23:00:00.000Z", "2046-03-11T23:00:00.000Z"],
    ];
    for (const endsAt of ["2046-03-12", "2046-03-12T10:00:00+01:00"]) {
      expect(
        await bothPlaced({
          all_day: true,
          starts_at: "2046-03-10",
          ends_at: endsAt,
          timezone: "Europe/Berlin",
        }),
        endsAt,
      ).toEqual([midnights, midnights]);
    }
  });

  it("covers the days a whole-day event's duration reaches, rounded up, when it states no end", async () => {
    for (const [duration, days] of [
      [172_800, 2],
      [172_801, 3],
      [90_000, 2],
    ] as const) {
      const first = "2046-03-09T23:00:00.000Z";
      const end = new Date(Date.parse(first) + days * 86_400_000).toISOString();
      expect(
        await bothPlaced({
          all_day: true,
          starts_at: "2046-03-10",
          duration,
          timezone: "Europe/Berlin",
        }),
        String(duration),
      ).toEqual([[[first, end]], [[first, end]]]);
    }
  });

  it("places a whole-day event as one day long when its end names its start day or an earlier one", async () => {
    const oneDay = [["2046-04-09T22:00:00.000Z", "2046-04-10T22:00:00.000Z"]];
    for (const endsAt of ["2046-04-10", "2046-04-08"]) {
      expect(
        await bothPlaced({
          all_day: true,
          starts_at: "2046-04-10",
          ends_at: endsAt,
          timezone: "Europe/Berlin",
        }),
        endsAt,
      ).toEqual([oneDay, oneDay]);
    }
    // The witness: an end one day later is what makes it two, so the day
    // above is not the only length a whole-day event is given.
    const [single] = await bothPlaced({
      all_day: true,
      starts_at: "2046-04-10",
      ends_at: "2046-04-12",
      timezone: "Europe/Berlin",
    });
    expect(single).toEqual([
      ["2046-04-09T22:00:00.000Z", "2046-04-11T22:00:00.000Z"],
    ]);
  });

  it("places a whole-day event as one day long when its duration is under a day", async () => {
    const oneDay = [["2046-04-09T22:00:00.000Z", "2046-04-10T22:00:00.000Z"]];
    for (const duration of [0, 3_600, 86_399]) {
      expect(
        await bothPlaced({
          all_day: true,
          starts_at: "2046-04-10",
          duration,
          timezone: "Europe/Berlin",
        }),
        String(duration),
      ).toEqual([oneDay, oneDay]);
    }
  });

  it("places a moved whole-day occurrence by its own days, in a window holding its slot and in one that does not", async () => {
    const series = await event({
      all_day: true,
      starts_at: "2046-05-07",
      timezone: "Europe/Berlin",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=3"],
    });
    const moved = await event({
      all_day: true,
      starts_at: "2046-05-20",
      timezone: "Europe/Berlin",
      original_starts_at: "2046-05-13T22:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    const ownDays = [["2046-05-19T22:00:00.000Z", "2046-05-20T22:00:00.000Z"]];

    const both = await window("2046-05-05T00:00:00Z", "2046-05-25T00:00:00Z");
    expect(
      both
        .filter((o) => o.item.id === moved)
        .map((o) => [o.starts_at, o.ends_at]),
    ).toEqual(ownDays);
    expect(
      both.filter((o) => o.item.id === series).map((o) => o.starts_at),
    ).toEqual(["2046-05-06T22:00:00.000Z", "2046-05-20T22:00:00.000Z"]);

    const alone = await window("2046-05-19T23:00:00Z", "2046-05-20T01:00:00Z");
    expect(
      alone
        .filter((o) => o.item.id === moved)
        .map((o) => [o.starts_at, o.ends_at]),
    ).toEqual(ownDays);
  });
});

describe("the window", () => {
  it("includes every event that overlaps it, and no event that ends as it opens", async () => {
    const running = await event({
      starts_at: "2041-07-01T22:00:00.000Z",
      ends_at: "2041-07-02T02:00:00.000Z",
    });
    const lasting = await event({
      starts_at: "2041-07-02T11:00:00.000Z",
      ends_at: "2041-07-03T02:00:00.000Z",
    });
    const ended = await event({
      starts_at: "2041-07-01T22:00:00.000Z",
      ends_at: "2041-07-02T00:00:00.000Z",
    });
    const shift = await event({
      starts_at: "2041-06-28T22:00:00.000Z",
      ends_at: "2041-06-29T06:00:00.000Z",
      recurrence: ["RRULE:FREQ=DAILY;COUNT=5"],
    });
    const rows = await window("2041-07-02T00:00:00Z", "2041-07-02T12:00:00Z");
    const ids = rows.map((o) => o.item.id);
    expect(ids).toContain(running);
    expect(ids).toContain(lasting);
    expect(ids).not.toContain(ended);
    expect(
      rows.filter((o) => o.series_id === shift).map((o) => o.starts_at),
    ).toEqual(["2041-07-01T22:00:00.000Z"]);
  });

  it("shows a moved occurrence only in the window its own times overlap", async () => {
    const series = await event({
      starts_at: "2042-08-04T10:00:00.000Z",
      ends_at: "2042-08-04T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=3"],
    });
    const moved = await event({
      starts_at: "2042-08-27T10:00:00.000Z",
      ends_at: "2042-08-27T11:00:00.000Z",
      original_starts_at: "2042-08-11T10:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status).toBe(201);

    const august = await window("2042-08-01T00:00:00Z", "2042-08-15T00:00:00Z");
    expect(
      august.filter((o) => o.series_id === series).map((o) => o.starts_at),
    ).toEqual(["2042-08-04T10:00:00.000Z"]);
    expect(august.some((o) => o.item.id === moved)).toBe(false);

    const later = await window("2042-08-15T00:00:00Z", "2042-09-01T00:00:00Z");
    expect(
      later.filter((o) => o.item.id === moved).map((o) => o.starts_at),
    ).toEqual(["2042-08-27T10:00:00.000Z"]);
  });

  it("includes an event with no length where it starts, from inclusive and to exclusive", async () => {
    const point = await event({ starts_at: "2041-08-12T10:00:00.000Z" });
    const ids = async (from: string, to: string) =>
      (await window(from, to)).map((o) => o.item.id);
    // The witness: a window one millisecond past the start holds it.
    expect(
      await ids("2041-08-12T09:00:00.000Z", "2041-08-12T10:00:00.001Z"),
    ).toContain(point);
    expect(
      await ids("2041-08-12T10:00:00.000Z", "2041-08-12T11:00:00.000Z"),
    ).toContain(point);
    expect(
      await ids("2041-08-12T09:00:00.000Z", "2041-08-12T10:00:00.000Z"),
    ).not.toContain(point);
  });

  it("ends an event that states no end at its start plus its duration", async () => {
    const hour = await event({
      starts_at: "2041-08-13T10:00:00.000Z",
      duration: 3600,
    });
    const ids = async (from: string, to: string) =>
      (await window(from, to)).map((o) => o.item.id);
    expect(
      await ids("2041-08-13T10:59:59.000Z", "2041-08-13T12:00:00.000Z"),
    ).toContain(hour);
    expect(
      await ids("2041-08-13T11:00:00.000Z", "2041-08-13T12:00:00.000Z"),
    ).not.toContain(hour);
  });

  it("includes an event that runs across the whole window, however long, and none that starts as the window ends", async () => {
    const ids = async (from: string, to: string) =>
      (await window(from, to)).map((o) => o.item.id);
    const year = await event({
      starts_at: "2071-01-01T00:00:00.000Z",
      ends_at: "2072-01-01T00:00:00.000Z",
    });
    const decades = await event({
      starts_at: "2061-01-01T00:00:00.000Z",
      ends_at: "2090-01-01T00:00:00.000Z",
    });
    const lasting = await event({
      starts_at: "2071-02-10T00:00:00.000Z",
      duration: 86400 * 200,
    });
    const starting = await event({
      starts_at: "2071-06-02T00:00:00.000Z",
      ends_at: "2071-06-02T01:00:00.000Z",
    });
    const before = await event({
      starts_at: "2071-05-31T23:00:00.000Z",
      ends_at: "2071-06-01T00:00:00.000Z",
    });
    const june = await ids(
      "2071-06-01T00:00:00.000Z",
      "2071-06-02T00:00:00.000Z",
    );
    expect(june).toContain(year);
    expect(june).toContain(decades);
    expect(june).toContain(lasting);
    expect(june).not.toContain(starting);
    expect(june).not.toContain(before);
    // The witnesses: a millisecond either way brings each edge event in.
    expect(
      await ids("2071-06-01T00:00:00.000Z", "2071-06-02T00:00:00.001Z"),
    ).toContain(starting);
    expect(
      await ids("2071-05-31T23:59:59.999Z", "2071-06-02T00:00:00.000Z"),
    ).toContain(before);
  });

  it("places a whole-day event in the window by the day it holds in a zone far ahead of or behind UTC", async () => {
    // Kiritimati is 14 hours ahead of UTC, so 1 March there runs from 10:00Z
    // on 28 February to 10:00Z on 1 March; Pago Pago is 11 hours behind, so
    // it runs from 11:00Z on 1 March to 11:00Z on 2 March.
    const ahead = await event({
      all_day: true,
      starts_at: "2071-03-01",
      timezone: "Pacific/Kiritimati",
    });
    const behind = await event({
      all_day: true,
      starts_at: "2071-03-01",
      timezone: "Pacific/Pago_Pago",
    });
    const ids = async (from: string, to: string) =>
      (await window(from, to)).map((o) => o.item.id);
    const early = await ids("2071-02-28T09:00:00Z", "2071-02-28T10:00:00Z");
    expect(early).not.toContain(ahead);
    expect(
      await ids("2071-02-28T09:00:00Z", "2071-02-28T10:00:00.001Z"),
    ).toContain(ahead);
    expect(await ids("2071-03-01T09:30:00Z", "2071-03-01T10:00:00Z")).toContain(
      ahead,
    );
    expect(
      await ids("2071-03-01T10:00:00Z", "2071-03-01T11:00:00Z"),
    ).not.toContain(ahead);
    expect(
      await ids("2071-03-01T10:00:00Z", "2071-03-01T11:00:00Z"),
    ).not.toContain(behind);
    expect(await ids("2071-03-02T10:59:59Z", "2071-03-02T12:00:00Z")).toContain(
      behind,
    );
    expect(
      await ids("2071-03-02T11:00:00Z", "2071-03-02T12:00:00Z"),
    ).not.toContain(behind);
    expect(
      await ids("2071-03-01T10:00:00Z", "2071-03-01T11:00:00.001Z"),
    ).toContain(behind);
  });

  it("includes a repeating event across the window whether the series began long before it or inside it", async () => {
    const old = await event({
      starts_at: "2065-06-01T09:00:00.000Z",
      ends_at: "2065-06-01T10:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;BYDAY=MO"],
    });
    const fresh = await event({
      starts_at: "2071-09-02T09:00:00.000Z",
      ends_at: "2071-09-02T10:00:00.000Z",
      recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
    });
    const rows = await window("2071-09-01T00:00:00Z", "2071-09-08T00:00:00Z");
    expect(
      rows.filter((o) => o.item.id === old).map((o) => o.starts_at),
    ).toEqual(["2071-09-07T09:00:00.000Z"]);
    expect(
      rows.filter((o) => o.item.id === fresh).map((o) => o.starts_at),
    ).toEqual([
      "2071-09-02T09:00:00.000Z",
      "2071-09-03T09:00:00.000Z",
      "2071-09-04T09:00:00.000Z",
    ]);
  });

  it("matches a moved occurrence to its series whatever their types, and answers only the type named", async () => {
    const declared = `rec-${ctx.runId}.meeting`;
    const registered = await client.registerType({
      id: declared,
      parent: "core.event",
      fields: {},
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const typed = async (type: string, properties: Record<string, unknown>) => {
      const r = await client.createItem({
        type,
        source: ctx.source,
        properties: { title: `recurrence ${ctx.runId}`, ...properties },
      });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };
    const link = async (series: string, moved: string) => {
      const edge = await client.createEdge({
        from_id: series,
        to_id: moved,
        edge_type: "parent-of",
      });
      expect(edge.status).toBe(201);
    };
    const filtered = async (from: string, to: string, type?: string) => {
      const r = await client.listOccurrences({ from, to, type });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return r.data.data as Row[];
    };

    const plainSeries = await typed("core.event", {
      starts_at: "2053-03-04T10:00:00.000Z",
      ends_at: "2053-03-04T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=3"],
    });
    const typedMove = await typed(declared, {
      starts_at: "2053-03-12T10:00:00.000Z",
      ends_at: "2053-03-12T11:00:00.000Z",
      original_starts_at: "2053-03-11T10:00:00.000Z",
    });
    await link(plainSeries, typedMove);
    const typedSeries = await typed(declared, {
      starts_at: "2054-03-04T10:00:00.000Z",
      ends_at: "2054-03-04T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=3"],
    });
    const plainMove = await typed("core.event", {
      starts_at: "2054-03-12T10:00:00.000Z",
      ends_at: "2054-03-12T11:00:00.000Z",
      original_starts_at: "2054-03-11T10:00:00.000Z",
    });
    await link(typedSeries, plainMove);

    // The witness: unfiltered, each series shows two slots and its move.
    for (const [from, to, series, moved] of [
      ["2053-03-01T00:00:00Z", "2053-03-20T00:00:00Z", plainSeries, typedMove],
      ["2054-03-01T00:00:00Z", "2054-03-20T00:00:00Z", typedSeries, plainMove],
    ] as const) {
      const rows = await filtered(from, to);
      expect(rows.filter((o) => o.item.id === series)).toHaveLength(2);
      expect(rows.filter((o) => o.item.id === moved)).toHaveLength(1);
    }

    const first = await filtered(
      "2053-03-01T00:00:00Z",
      "2053-03-20T00:00:00Z",
      declared,
    );
    expect(first.filter((o) => o.item.id === plainSeries)).toEqual([]);
    const move = first.filter((o) => o.item.id === typedMove);
    expect(move).toHaveLength(1);
    expect(move[0]?.series_id).toBe(plainSeries);
    expect(move[0]?.replaces).toBe("2053-03-11T10:00:00.000Z");

    const second = await filtered(
      "2054-03-01T00:00:00Z",
      "2054-03-20T00:00:00Z",
      declared,
    );
    expect(second.filter((o) => o.item.id === plainMove)).toEqual([]);
    expect(
      second
        .filter((o) => o.item.id === typedSeries)
        .map((o) => o.starts_at)
        .sort(),
    ).toEqual(["2054-03-04T10:00:00.000Z", "2054-03-18T10:00:00.000Z"]);
  });

  it("carries series_id and replaces on a moved occurrence in a window that holds only its new time", async () => {
    const series = await event({
      starts_at: "2047-03-04T10:00:00.000Z",
      ends_at: "2047-03-04T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=3"],
    });
    const moved = await event({
      starts_at: "2047-05-14T10:00:00.000Z",
      ends_at: "2047-05-14T11:00:00.000Z",
      original_starts_at: "2047-03-11T10:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status).toBe(201);

    // The witness: the series is live, and a window holding the slot it
    // left shows nothing there.
    const first = await window("2047-03-04T00:00:00Z", "2047-03-05T00:00:00Z");
    expect(first.filter((o) => o.series_id === series)).toHaveLength(1);
    const slot = await window("2047-03-11T00:00:00Z", "2047-03-12T00:00:00Z");
    expect(slot.filter((o) => o.series_id === series)).toEqual([]);

    const rows = await window("2047-05-13T00:00:00Z", "2047-05-15T00:00:00Z");
    expect(rows.filter((o) => o.series_id === series)).toHaveLength(1);
    const shown = rows.filter((o) => o.item.id === moved);
    expect(shown).toHaveLength(1);
    expect(shown[0]?.starts_at).toBe("2047-05-14T10:00:00.000Z");
    expect(shown[0]?.series_id).toBe(series);
    expect(shown[0]?.replaces).toBe("2047-03-11T10:00:00.000Z");
  });

  it("carries series_id and replaces on a moved occurrence in a window that holds both times", async () => {
    const series = await event({
      starts_at: "2048-08-03T10:00:00.000Z",
      ends_at: "2048-08-03T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=4"],
    });
    const moved = await event({
      starts_at: "2048-08-12T10:00:00.000Z",
      ends_at: "2048-08-12T11:00:00.000Z",
      original_starts_at: "2048-08-10T10:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status).toBe(201);

    const rows = await window("2048-08-01T00:00:00Z", "2048-08-25T00:00:00Z");
    const shown = rows.filter((o) => o.item.id === moved);
    expect(shown).toHaveLength(1);
    expect(shown[0]?.starts_at).toBe("2048-08-12T10:00:00.000Z");
    expect(shown[0]?.series_id).toBe(series);
    expect(shown[0]?.replaces).toBe("2048-08-10T10:00:00.000Z");
    expect(
      rows
        .filter((o) => o.series_id === series && o.item.id === series)
        .map((o) => o.starts_at),
    ).toEqual([
      "2048-08-03T10:00:00.000Z",
      "2048-08-17T10:00:00.000Z",
      "2048-08-24T10:00:00.000Z",
    ]);
  });

  it("leaves empty the slot of a multi-week occurrence in a window that holds the slot long after it began", async () => {
    // Each occurrence runs 20 days, so a window on 15 May holds the occurrence
    // that began on 2 May, 13 days before it.
    const series = await event({
      starts_at: "2055-05-02T10:00:00.000Z",
      duration: 20 * 86400,
      recurrence: ["RRULE:FREQ=MONTHLY;COUNT=3"],
    });
    const moved = await event({
      starts_at: "2058-08-01T10:00:00.000Z",
      ends_at: "2058-08-01T11:00:00.000Z",
      original_starts_at: "2055-05-02T10:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status).toBe(201);

    const own = (rows: Row[]) =>
      rows.filter((o) => o.item.id === series || o.item.id === moved);
    // The witnesses: the next occurrence still runs in a window of the same
    // kind, and the moved one shows at its new time.
    expect(
      own(await window("2055-06-15T00:00:00Z", "2055-06-16T00:00:00Z")).map(
        (o) => o.starts_at,
      ),
    ).toEqual(["2055-06-02T10:00:00.000Z"]);
    expect(
      own(await window("2058-08-01T00:00:00Z", "2058-08-02T00:00:00Z")).map(
        (o) => o.item.id,
      ),
    ).toEqual([moved]);
    expect(
      own(await window("2055-05-15T00:00:00Z", "2055-05-16T00:00:00Z")),
    ).toEqual([]);
  });

  it("refuses a window longer than 400 days, and one holding more than 5000 occurrences", async () => {
    const long = await client.listOccurrences({
      from: "2043-01-01T00:00:00Z",
      to: "2044-02-06T00:00:00Z",
    });
    expect(long.status).toBe(400);
    expect(long.error?.error.code).toBe("validation_error");
    expect(long.error?.error.details?.max_days).toBe(400);

    // Three series of 1,800 a minute each: under the per-series ceiling and
    // over the window's.
    for (const hour of ["00", "01", "02"]) {
      await event({
        starts_at: `2046-01-01T${hour}:00:00.000Z`,
        recurrence: ["RRULE:FREQ=MINUTELY;COUNT=1800"],
      });
    }
    const full = await client.listOccurrences({
      from: "2046-01-01T00:00:00Z",
      to: "2046-01-03T00:00:00Z",
    });
    expect(full.status).toBe(400);
    expect(full.error?.error.code).toBe("validation_error");
    expect(full.error?.error.details?.max_occurrences).toBe(5000);
  });

  it("takes a window of exactly 400 days and refuses one a millisecond longer", async () => {
    const from = Date.parse("2060-01-01T00:00:00.000Z");
    const to = (days: number, extraMs = 0) =>
      new Date(from + days * 86_400_000 + extraMs).toISOString();
    const taken = await client.listOccurrences({
      from: new Date(from).toISOString(),
      to: to(400),
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);

    const refused = await client.listOccurrences({
      from: new Date(from).toISOString(),
      to: to(400, 1),
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.max_days).toBe(400);
  });

  it("takes a window holding exactly 5000 occurrences and refuses one holding 5001", async () => {
    // Under the ceiling a single series has, and in a year no other fixture
    // writes to.
    for (const [hour, count] of [
      ["00", 1800],
      ["01", 1800],
      ["02", 1400],
    ] as const) {
      await event({
        starts_at: `2047-03-01T${hour}:00:00.000Z`,
        recurrence: [`RRULE:FREQ=MINUTELY;COUNT=${String(count)}`],
      });
    }
    const query = {
      from: "2047-03-01T00:00:00Z",
      to: "2047-03-03T00:00:00Z",
    };
    const taken = await client.listOccurrences(query);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
    expect(taken.data.data).toHaveLength(5000);

    await event({ starts_at: "2047-03-02T12:00:00.000Z" });
    const refused = await client.listOccurrences(query);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.max_occurrences).toBe(5000);
  });
});

const TOO_MANY_DATES =
  "RDATE:" + Array.from({ length: 1_001 }, () => "20410201T090000Z").join(",");

describe("what a write may store", () => {
  it.each([
    [
      "a rule that names no date that exists",
      { recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"] },
      "recurrence",
    ],
    [
      "a rule that names no date that exists, by the day",
      { recurrence: ["RRULE:FREQ=DAILY;BYMONTH=4;BYMONTHDAY=31"] },
      "recurrence",
    ],
    [
      "a rule no read can unfold",
      { recurrence: ["RRULE:FREQ=HOURLY;INTERVAL=24;BYHOUR=5"] },
      "recurrence",
    ],
    [
      "a rule that cannot be read",
      { recurrence: ["RRULE:INTERVAL=2"] },
      "recurrence",
    ],
    [
      "an EXRULE",
      { recurrence: ["RRULE:FREQ=DAILY;COUNT=3", "EXRULE:FREQ=WEEKLY"] },
      "recurrence",
    ],
    [
      "an RDATE period",
      {
        recurrence: ["RDATE;VALUE=PERIOD:20410201T090000Z/PT1H"],
      },
      "recurrence",
    ],
    [
      "COUNT and UNTIL together",
      { recurrence: ["RRULE:FREQ=DAILY;COUNT=3;UNTIL=20410301T000000Z"] },
      "recurrence",
    ],
    [
      "an unknown rule part",
      { recurrence: ["RRULE:FREQ=DAILY;BYFORTNIGHT=2"] },
      "recurrence",
    ],
    [
      "a numbered weekday on a weekly rule",
      { recurrence: ["RRULE:FREQ=WEEKLY;BYDAY=2TU"] },
      "recurrence",
    ],
    [
      "a day of the month on a weekly rule",
      { recurrence: ["RRULE:FREQ=WEEKLY;BYMONTHDAY=15"] },
      "recurrence",
    ],
    [
      "a day of the year on a daily rule",
      { recurrence: ["RRULE:FREQ=DAILY;BYYEARDAY=100"] },
      "recurrence",
    ],
    [
      "a week of the year on a monthly rule",
      { recurrence: ["RRULE:FREQ=MONTHLY;BYWEEKNO=10"] },
      "recurrence",
    ],
    [
      "a rule that counts more than one occurrence and names no date that exists",
      {
        recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30;COUNT=2"],
      },
      "recurrence",
    ],
    ["a duration below zero", { duration: -1 }, "duration"],
    [
      "a rule with no start to unfold from",
      {
        starts_at: undefined,
        recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
      },
      "recurrence",
    ],
    ["a length no instant can hold", { duration: 1e13 }, "duration"],
    [
      "a second RRULE",
      { recurrence: ["RRULE:FREQ=DAILY", "RRULE:FREQ=WEEKLY"] },
      "recurrence",
    ],
    [
      "more added dates than a series may carry",
      {
        recurrence: [TOO_MANY_DATES],
      },
      "recurrence",
    ],
    [
      "a zone the zone database does not resolve",
      { timezone: "Europe/Berlim" },
      "timezone",
    ],
    [
      "an end zone the zone database does not resolve",
      { end_timezone: "UTC+1" },
      "end_timezone",
    ],
    [
      "an end zone given as an offset",
      { end_timezone: "+01:00" },
      "end_timezone",
    ],
  ])("refuses %s, naming the field", async (_label, bad, field) => {
    const r = await client.createItem({
      type: "core.event",
      source: ctx.source,
      properties: {
        title: `refused ${ctx.runId}`,
        starts_at: "2041-01-15T09:00:00.000Z",
        ...bad,
      },
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("invalid_properties");
    expect(fields(r.error?.error.details)).toEqual([`/properties/${field}`]);
  });

  it("refuses the same rule added by an update or a bulk write, and stores none of it", async () => {
    const id = await event({ starts_at: "2041-01-15T09:00:00.000Z" });
    const read = await client.getItem(id);
    const patch = await client.updateItem(id, {
      version: read.data.item.version,
      properties: {
        recurrence: ["RRULE:FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30"],
      },
    });
    expect(patch.status).toBe(400);
    expect(patch.error?.error.code).toBe("invalid_properties");
    expect(fields(patch.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    const bulk = await client.bulkItems({
      atomic: false,
      items: [
        {
          type: "core.event",
          source: ctx.source,
          properties: {
            title: `refused in bulk ${ctx.runId}`,
            starts_at: "2041-01-15T09:00:00.000Z",
            recurrence: ["RRULE:FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30"],
          },
        },
      ],
    });
    expect(bulk.status).toBe(200);
    const entry = (
      bulk.data as unknown as {
        results: { outcome: string; error?: { code: string } }[];
      }
    ).results[0];
    expect(entry?.outcome).toBe("errored");
    expect(entry?.error?.code).toBe("invalid_properties");
    expect(
      (await client.getItem(id)).data.item.properties.recurrence,
    ).toBeUndefined();
  });

  it("refuses it on a bulk-action patch per item, and in a restored archive", async ({
    signal,
  }) => {
    const tag = `recurrence-${ctx.runId}`;
    const r = await client.createItem({
      type: "core.event",
      source: ctx.source,
      properties: {
        title: `patched ${ctx.runId}`,
        starts_at: "2041-01-15T09:00:00.000Z",
      },
      tags: [tag],
    });
    expect(r.status).toBe(201);
    trackItem(ctx, r.data.item.id);
    const queued = await client.bulkAction({
      action: "update_properties",
      patch: { recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"] },
      filter: { tags: [tag] },
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const job = await client.pollBulkActionToTerminal(
      (queued.data as { id: string }).id,
      signal,
    );
    expect(job.result?.succeeded).toBe(0);
    expect(job.result?.errors?.[0]?.code).toBe("invalid_properties");
    expect(
      (await client.getItem(r.data.item.id)).data.item.properties.recurrence,
    ).toBeUndefined();

    const archivedId = uuidv7();
    const archived = (recurrence: string[]) =>
      itemsArchive([
        {
          id: archivedId,
          type: "core.event",
          source: ctx.source,
          properties: {
            title: `archived ${ctx.runId}`,
            starts_at: "2041-01-15T09:00:00.000Z",
            recurrence,
          },
        },
      ]);
    const owner = getOwnerClient();
    const refused = await owner.restoreArchive(
      archived(["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"]),
    );
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);
    // The witness: the same archive with an ordinary rule restores.
    const taken = await owner.restoreArchive(
      archived(["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=28"]),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
    trackItem(ctx, archivedId);
  });

  it("takes the nearest rule each of those refusals turns away", async () => {
    for (const recurrence of [
      ["RRULE:FREQ=DAILY;COUNT=3"],
      ["RRULE:FREQ=DAILY;UNTIL=20410301T000000Z"],
      ["RRULE:FREQ=DAILY;COUNT=3", "RDATE:20410201T090000Z"],
      ["RRULE:FREQ=MONTHLY;BYDAY=2TU"],
      ["RRULE:FREQ=MONTHLY;BYMONTHDAY=15"],
      ["RRULE:FREQ=YEARLY;BYYEARDAY=100"],
      ["RRULE:FREQ=YEARLY;BYWEEKNO=10"],
      ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30;COUNT=1"],
    ]) {
      await event({ starts_at: "2041-01-15T09:00:00.000Z", recurrence });
    }
    await event({ starts_at: "2041-01-15T09:00:00.000Z", duration: 0 });
  });

  it("refuses a recurrence over 40,000 characters in all and takes one of exactly 40,000", async () => {
    // Blank padding is read as nothing, so the characters counted are the
    // only thing that differs. The count is of every line together.
    const lines = (padding: number) => [
      " ".repeat(padding) + "RRULE:FREQ=DAILY;COUNT=2",
      " ".repeat(20_000) + "EXDATE:20410201T090000Z",
    ];
    const exact = 40_000 - ("RRULE:FREQ=DAILY;COUNT=2".length + 20_000 + 23);
    expect(lines(exact).join("")).toHaveLength(40_000);
    await event({
      starts_at: "2041-01-15T09:00:00.000Z",
      recurrence: lines(exact),
    });

    const refused = await client.createItem({
      type: "core.event",
      source: ctx.source,
      properties: {
        title: `refused ${ctx.runId}`,
        starts_at: "2041-01-15T09:00:00.000Z",
        recurrence: lines(exact + 1),
      },
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);
  });

  it("takes an ordinary series, a fixed-offset zone and a leap day", async () => {
    await event({
      starts_at: "2044-02-29T09:00:00.000Z",
      timezone: "Etc/GMT+5",
      recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29"],
    });
  });
});

describe("a task's recurrence", () => {
  const WEEKLY = ["RRULE:FREQ=WEEKLY;BYDAY=MO"];

  async function createTask(
    properties: Record<string, unknown>,
    type = "core.task",
  ) {
    return client.createItem({
      type,
      source: ctx.source,
      properties: { title: `task recurrence ${ctx.runId}`, ...properties },
    });
  }

  it("takes a weekly rule on a task with a due_at, or with only a starts_at, and reads it back unchanged", async () => {
    for (const dates of [
      { due_at: "2041-03-04T09:00:00.000Z" },
      { starts_at: "2041-03-04T09:00:00.000Z" },
    ]) {
      const r = await createTask({ ...dates, recurrence: WEEKLY });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      const read = await client.getItem(r.data.item.id);
      expect(read.data.item.properties.recurrence).toEqual(WEEKLY);
    }
  });

  const DUE = { due_at: "2041-03-04T09:00:00.000Z" };
  const REFUSED: [string, Record<string, unknown>][] = [
    ["no due_at and no starts_at", { recurrence: WEEKLY }],
    [
      "a line that cannot be read",
      { ...DUE, recurrence: ["RRULE:INTERVAL=2"] },
    ],
    [
      "two RRULEs",
      { ...DUE, recurrence: ["RRULE:FREQ=DAILY", "RRULE:FREQ=WEEKLY"] },
    ],
    [
      "an EXRULE",
      {
        ...DUE,
        recurrence: ["RRULE:FREQ=DAILY;COUNT=3", "EXRULE:FREQ=WEEKLY"],
      },
    ],
    [
      "an RDATE period",
      { ...DUE, recurrence: ["RDATE;VALUE=PERIOD:20410401T090000Z/PT1H"] },
    ],
    [
      "a part the frequency does not define",
      { ...DUE, recurrence: ["RRULE:FREQ=WEEKLY;BYDAY=2TU"] },
    ],
    [
      "a rule that names no date that exists",
      { ...DUE, recurrence: ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"] },
    ],
    [
      "a rule no read can unfold",
      { ...DUE, recurrence: ["RRULE:FREQ=HOURLY;INTERVAL=24;BYHOUR=5"] },
    ],
    [
      "more added dates than a series may carry",
      { ...DUE, recurrence: [TOO_MANY_DATES] },
    ],
    [
      "more than 40,000 characters in all",
      { ...DUE, recurrence: [" ".repeat(40_000) + "RRULE:FREQ=DAILY;COUNT=2"] },
    ],
  ];

  it.each(REFUSED)(
    "refuses a task with %s, naming recurrence",
    async (_label, bad) => {
      const r = await createTask(bad);
      expect(r.status).toBe(400);
      expect(r.error?.error.code).toBe("invalid_properties");
      expect(fields(r.error?.error.details)).toEqual([
        "/properties/recurrence",
      ]);
    },
  );

  it("refuses a task's rule on a bulk write, a bulk-action patch and a restored archive", async ({
    signal,
  }) => {
    const bad = ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"];
    const bulk = await client.bulkItems({
      atomic: false,
      items: [
        {
          type: "core.task",
          source: ctx.source,
          properties: { title: `bulk ${ctx.runId}`, ...DUE, recurrence: bad },
        },
      ],
    });
    expect(bulk.status).toBe(200);
    const entry = (
      bulk.data as unknown as {
        results: { outcome: string; error?: { code: string } }[];
      }
    ).results[0];
    expect(entry?.outcome).toBe("errored");
    expect(entry?.error?.code).toBe("invalid_properties");

    const tag = `task-recurrence-${ctx.runId}`;
    const made = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: `patched ${ctx.runId}`, ...DUE },
      tags: [tag],
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const queued = await client.bulkAction({
      action: "update_properties",
      patch: { recurrence: bad },
      filter: { tags: [tag] },
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const job = await client.pollBulkActionToTerminal(
      (queued.data as { id: string }).id,
      signal,
    );
    expect(job.result?.succeeded).toBe(0);
    expect(job.result?.errors?.[0]?.code).toBe("invalid_properties");

    const archivedId = uuidv7();
    const archived = (recurrence: string[]) =>
      itemsArchive([
        {
          id: archivedId,
          type: "core.task",
          source: ctx.source,
          properties: { title: `archived ${ctx.runId}`, ...DUE, recurrence },
        },
      ]);
    const owner = getOwnerClient();
    const refused = await owner.restoreArchive(archived(bad));
    expect(refused.status).toBe(400);
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);
    // The witness: the same archive with an ordinary rule restores.
    const taken = await owner.restoreArchive(archived(WEEKLY));
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
    trackItem(ctx, archivedId);
  });

  it("holds a type under core.task to the same rules, on a create and on an update", async () => {
    const declared = `task-recurrence-${ctx.runId}.chore`;
    const registered = await client.registerType({
      id: declared,
      parent: "core.task",
      fields: {},
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);

    const refused = await createTask({ recurrence: WEEKLY }, declared);
    expect(refused.status).toBe(400);
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    const made = await createTask(
      { due_at: "2041-03-04T09:00:00.000Z" },
      declared,
    );
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const patch = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: {
        recurrence: ["RRULE:FREQ=MONTHLY;BYMONTH=2;BYMONTHDAY=30"],
      },
    });
    expect(patch.status).toBe(400);
    expect(patch.error?.error.code).toBe("invalid_properties");
    expect(fields(patch.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);
  });

  it("takes a task's time zone and reads it back, on a date, an instant and a type under core.task", async () => {
    const declared = `task-zone-${ctx.runId}.chore`;
    const registered = await client.registerType({
      id: declared,
      parent: "core.task",
      fields: {
        timezone: { type: "string", description: "Where it is done." },
      },
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    for (const [type, dates] of [
      ["core.task", { due_at: "2041-03-04" }],
      ["core.task", { starts_at: "2041-03-04T09:00:00.000Z" }],
      [declared, { due_at: "2041-03-04T09:00:00.000Z" }],
    ] as const) {
      const r = await createTask(
        { ...dates, timezone: "Europe/Berlin", recurrence: WEEKLY },
        type,
      );
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      const read = await client.getItem(r.data.item.id);
      expect(read.data.item.properties.timezone).toBe("Europe/Berlin");
    }
  });

  it.each(["europe/berlin", "+01:00", "Mars/Olympus", "", 3])(
    "refuses the task time zone %j on a create and an update, naming timezone",
    async (zone) => {
      const refused = await createTask({ ...DUE, timezone: zone });
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("invalid_properties");
      expect(fields(refused.error?.error.details)).toEqual([
        "/properties/timezone",
      ]);

      const made = await createTask(DUE);
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackItem(ctx, made.data.item.id);
      const patch = await client.updateItem(made.data.item.id, {
        version: made.data.item.version,
        properties: { timezone: zone },
      });
      expect(patch.status).toBe(400);
      expect(fields(patch.error?.error.details)).toEqual([
        "/properties/timezone",
      ]);

      // The witness: the same update naming a zone the database spells is taken.
      const taken = await client.updateItem(made.data.item.id, {
        version: made.data.item.version,
        properties: { timezone: "Europe/Berlin" },
      });
      expect(taken.status, JSON.stringify(taken.error)).toBe(200);
    },
  );

  it("judges a task's rule against its first date in the task's zone, and in UTC without one", async () => {
    // 09:00 UTC is 05:00 in Halifax in March, so the rule repeats at the hour its first date holds.
    const rule = ["RRULE:FREQ=HOURLY;INTERVAL=24;BYHOUR=5"];
    const refused = await createTask({ ...DUE, recurrence: rule });
    expect(refused.status).toBe(400);
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    const elsewhere = await createTask({
      ...DUE,
      timezone: "Europe/Berlin",
      recurrence: rule,
    });
    expect(elsewhere.status).toBe(400);
    expect(fields(elsewhere.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    const taken = await createTask({
      ...DUE,
      timezone: "America/Halifax",
      recurrence: rule,
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
    trackItem(ctx, taken.data.item.id);
  });

  it("refuses a rule that repeats by hours on a task whose due_at is a day with no time", async () => {
    const hourly = ["RRULE:FREQ=HOURLY"];
    for (const [dates, recurrence, timezone] of [
      [{ due_at: "2041-03-04" }, hourly, undefined],
      [{ due_at: "2041-03-04" }, hourly, "America/Los_Angeles"],
      [{ due_at: "2041-03-04" }, ["RRULE:FREQ=DAILY;BYHOUR=9"], undefined],
      [{ starts_at: "2041-03-04" }, hourly, undefined],
      [
        { starts_at: "2041-03-04" },
        ["RRULE:FREQ=DAILY;BYMINUTE=30"],
        undefined,
      ],
    ] as const) {
      const refused = await createTask({ ...dates, timezone, recurrence });
      expect(refused.status, JSON.stringify(dates)).toBe(400);
      expect(fields(refused.error?.error.details)).toEqual([
        "/properties/recurrence",
      ]);
    }
    // The witness: a rule by days on the same dates is taken, in the same zone.
    for (const dates of [
      { due_at: "2041-03-04" },
      { starts_at: "2041-03-04" },
    ]) {
      const taken = await createTask({
        ...dates,
        timezone: "America/Los_Angeles",
        recurrence: ["RRULE:FREQ=DAILY"],
      });
      expect(taken.status, JSON.stringify(taken.error)).toBe(201);
      trackItem(ctx, taken.data.item.id);
    }
  });

  it("judges a stored whole-day task's rule by hours only where a write changes its rule or its dates", async () => {
    const stored = uuidv7();
    const owner = getOwnerClient();
    const restored = await owner.restoreArchive(
      itemsArchive([
        {
          id: stored,
          type: "core.task",
          source: ctx.source,
          properties: {
            title: `stored hours ${ctx.runId}`,
            due_at: "2041-03-04",
            recurrence: ["RRULE:FREQ=DAILY;BYHOUR=9"],
          },
        },
      ]),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    trackItem(ctx, stored);

    const held = await client.getItem(stored);
    expect(held.data.item.properties.recurrence).toEqual([
      "RRULE:FREQ=DAILY;BYHOUR=9",
    ]);
    const done = await client.updateItem(stored, {
      version: held.data.item.version,
      properties: { status: "completed" },
    });
    expect(done.status, JSON.stringify(done.error)).toBe(200);

    const hourly = await client.updateItem(stored, {
      version: done.data.item.version,
      properties: { recurrence: ["RRULE:FREQ=HOURLY"] },
    });
    expect(hourly.status).toBe(400);
    expect(fields(hourly.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    const moved = await client.updateItem(stored, {
      version: done.data.item.version,
      properties: { due_at: "2041-03-05" },
    });
    expect(moved.status).toBe(400);
    expect(fields(moved.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    // The witness: the same change to a rule by days is taken.
    const daily = await client.updateItem(stored, {
      version: done.data.item.version,
      properties: { recurrence: ["RRULE:FREQ=DAILY"] },
    });
    expect(daily.status, JSON.stringify(daily.error)).toBe(200);
  });

  it("judges a stored task time zone that names no zone only where a write changes it", async () => {
    const stored = uuidv7();
    const owner = getOwnerClient();
    const restored = await owner.restoreArchive(
      itemsArchive([
        {
          id: stored,
          type: "core.task",
          source: ctx.source,
          properties: {
            title: `stored zone ${ctx.runId}`,
            ...DUE,
            timezone: "the shed",
            recurrence: WEEKLY,
          },
        },
      ]),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    trackItem(ctx, stored);

    const held = await client.getItem(stored);
    expect(held.data.item.properties.timezone).toBe("the shed");
    const unrelated = await client.updateItem(stored, {
      version: held.data.item.version,
      properties: { title: `stored zone renamed ${ctx.runId}` },
    });
    expect(unrelated.status, JSON.stringify(unrelated.error)).toBe(200);

    // The witness: the same text, written afresh, is refused.
    const changed = await client.updateItem(stored, {
      version: unrelated.data.item.version,
      properties: { timezone: "the garage" },
    });
    expect(changed.status).toBe(400);
    expect(fields(changed.error?.error.details)).toEqual([
      "/properties/timezone",
    ]);
  });

  it("refuses a task's rule removed from its dates by a replacing write, naming recurrence", async () => {
    const made = await createTask({ ...DUE, recurrence: WEEKLY });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);

    const refused = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: { title: `task recurrence ${ctx.runId}`, recurrence: WEEKLY },
      properties_mode: "replace",
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(fields(refused.error?.error.details)).toEqual([
      "/properties/recurrence",
    ]);

    // The witness: the same replacing write that keeps the date is taken.
    const taken = await client.updateItem(made.data.item.id, {
      version: made.data.item.version,
      properties: {
        title: `task recurrence ${ctx.runId}`,
        ...DUE,
        recurrence: WEEKLY,
      },
      properties_mode: "replace",
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("holds the conflicted copy of a stale write to the same rule, on a task and an event", async () => {
    const bad = ["RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"];
    for (const [parent, dates] of [
      ["core.task", DUE],
      ["core.event", { starts_at: "2041-03-04T09:00:00.000Z" }],
    ] as const) {
      const type = `task-recurrence-${ctx.runId}.${parent.slice(5)}-copy`;
      const registered = await client.registerType({
        id: type,
        parent,
        fields: {},
        merge_policy: { fields: { recurrence: "keep_both_copies" } },
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);

      const listed = async () => {
        const items = await client.listItems({ type, limit: 100 });
        expect(items.status).toBe(200);
        return items.data.data.map((item) => item.id).sort();
      };
      const collide = async (stale: string[]) => {
        const made = await client.createItem({
          type,
          source: ctx.source,
          properties: {
            title: `copy ${ctx.runId}`,
            ...dates,
            recurrence: WEEKLY,
          },
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        trackItem(ctx, made.data.item.id);
        const { id, version } = made.data.item;
        const moved = await client.updateItem(id, {
          version,
          properties: { recurrence: ["RRULE:FREQ=DAILY;COUNT=5"] },
        });
        expect(moved.status, JSON.stringify(moved.error)).toBe(200);
        const before = await listed();
        const r = await client.rawRequest<{
          conflict_resolution?: { conflicted_copy_id?: string };
        }>(`/items/${id}?conflict=auto`, {
          method: "PATCH",
          body: { properties: { recurrence: stale }, version },
        });
        return { id, moved, r, before };
      };

      const refused = await collide(bad);
      expect(
        refused.r.status,
        `${parent}: ${JSON.stringify(refused.r.data)}`,
      ).toBe(400);
      expect(refused.r.error?.error.code).toBe("invalid_properties");
      expect(fields(refused.r.error?.error.details)).toEqual([
        "/properties/recurrence",
      ]);
      expect(await listed(), "a copy was written").toEqual(refused.before);
      const kept = await client.getItem(refused.id);
      expect(kept.data.item.version).toBe(refused.moved.data.item.version);

      // The witness: a rule that can be unfolded makes the copy.
      const taken = await collide(["RRULE:FREQ=WEEKLY;BYDAY=TU"]);
      expect(taken.r.status, JSON.stringify(taken.r.data)).toBe(200);
      const copyId = taken.r.data.conflict_resolution?.conflicted_copy_id;
      expect(copyId, `${parent}: no copy was written`).toBeTruthy();
      trackItem(ctx, String(copyId));
    }
  });

  it("leaves a repeating task out of GET /occurrences, which answers the event beside it", async () => {
    const from = "2041-03-04T00:00:00Z";
    const to = "2041-03-12T00:00:00Z";
    const task = await createTask({
      due_at: "2041-03-04T09:00:00.000Z",
      starts_at: "2041-03-04T09:00:00.000Z",
      recurrence: WEEKLY,
    });
    expect(task.status, JSON.stringify(task.error)).toBe(201);
    trackItem(ctx, task.data.item.id);
    const meeting = await event({
      starts_at: "2041-03-04T09:00:00.000Z",
      recurrence: WEEKLY,
    });

    for (const type of [undefined, "core.task"]) {
      const r = await client.listOccurrences({ from, to, type });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      const ids = r.data.data.map((o) => o.item.id);
      expect(ids).not.toContain(task.data.item.id);
      // The witness: the same rule on an event is unfolded in this window.
      if (type === undefined) expect(ids).toContain(meeting);
    }
  });
});

describe("a series with more occurrences in the window than it may unfold", () => {
  const MAY_UNFOLD = 2000;

  it("says expansion_incomplete when a series has more occurrences in the window than it may unfold", async () => {
    const read = async (from: string, to: string) => {
      const r = await client.listOccurrences({ from, to });
      expect(r.status, JSON.stringify(r.error)).toBe(200);
      return r.data as unknown as {
        data: Row[];
        expansion_incomplete?: boolean;
        series_errors?: { item_id: string }[];
        scan: { series_unexpanded: number };
      };
    };

    // The witness: a series with exactly as many as it may unfold is
    // unfolded whole and drawn no error.
    const atLimit = await event({
      starts_at: "2049-03-01T00:00:00.000Z",
      recurrence: [`RRULE:FREQ=MINUTELY;COUNT=${String(MAY_UNFOLD)}`],
    });
    const whole = await read("2049-03-01T00:00:00Z", "2049-03-04T00:00:00Z");
    expect(whole.data.filter((o) => o.series_id === atLimit)).toHaveLength(
      MAY_UNFOLD,
    );
    expect(
      (whole.series_errors ?? []).filter((e) => e.item_id === atLimit),
    ).toEqual([]);

    const pastLimit = await event({
      starts_at: "2049-01-01T00:00:00.000Z",
      recurrence: [`RRULE:FREQ=MINUTELY;COUNT=${String(MAY_UNFOLD + 1)}`],
    });
    const cut = await read("2049-01-01T00:00:00Z", "2049-01-04T00:00:00Z");
    expect(cut.data.filter((o) => o.series_id === pastLimit)).toEqual([]);
    expect(
      (cut.series_errors ?? []).filter((e) => e.item_id === pastLimit),
    ).toHaveLength(1);
    expect(cut.scan.series_unexpanded).toBeGreaterThanOrEqual(1);
    expect(cut.expansion_incomplete).toBe(true);
  });
});

describe("a rule too costly to unfold", () => {
  it("is stopped inside its walk and named, and the rest of the window answers", async () => {
    // Writable, because it repeats at once; its age is what makes it too
    // costly to walk to a window decades later. Removed at once, so the
    // other files' reads in the run do not walk it too.
    const costly = await event({
      starts_at: "1990-01-15T09:00:00.000Z",
      recurrence: ["RRULE:FREQ=SECONDLY"],
    });
    const meeting = await event({ starts_at: "2041-09-02T09:00:00.000Z" });
    try {
      const r = await client.listOccurrences({
        from: "2041-09-01T00:00:00Z",
        to: "2041-09-08T00:00:00Z",
      });
      expect(r.status).toBe(200);
      const ids = r.data.data.map((o) => o.item.id);
      expect(ids).toContain(meeting);
      expect(ids).not.toContain(costly);
      const named = (
        r.data as unknown as { series_errors?: { item_id: string }[] }
      ).series_errors?.filter((e) => e.item_id === costly);
      expect(named).toHaveLength(1);
      const partial = r.data as unknown as {
        expansion_incomplete?: boolean;
        scan: { series_unexpanded: number };
      };
      expect(partial.expansion_incomplete).toBe(true);
      expect(partial.scan.series_unexpanded).toBeGreaterThanOrEqual(1);
    } finally {
      await client.deleteItem(costly);
    }
  });
});

describe("a series that takes too long to unfold", () => {
  // Expiry at the first deadline check is independent of machine speed.
  it(
    "is left out of data and named when it passes the time bound, and answers whole under it",
    async () => {
      const server = await bootFreshServer("recurrence-time-bound");
      try {
        const owned = new MarfaClient({
          baseUrl: server.apiUrl,
          apiKey: server.workingKey,
        });
        const created = await owned.createItem({
          type: "core.event",
          properties: {
            title: "walks tens of thousands of minutes",
            starts_at: "2041-08-01T21:30:00.000Z",
            recurrence: ["RRULE:FREQ=MINUTELY"],
          },
        });
        expect(created.status, JSON.stringify(created.error)).toBe(201);
        const id = created.data.item.id;
        const meeting = await owned.createItem({
          type: "core.event",
          properties: {
            title: "an ordinary event in the window",
            starts_at: "2041-09-01T22:00:30.000Z",
          },
        });
        expect(meeting.status, JSON.stringify(meeting.error)).toBe(201);
        const read = async () => {
          const r = await owned.listOccurrences({
            from: "2041-09-01T22:00:00Z",
            to: "2041-09-01T22:01:00Z",
          });
          expect(r.status, JSON.stringify(r.error)).toBe(200);
          return r.data as unknown as {
            data: { series_id?: string; item: { id: string } }[];
            series_errors?: { item_id: string }[];
            expansion_incomplete?: boolean;
          };
        };

        const whole = await read();
        expect(whole.data.filter((o) => o.series_id === id)).toHaveLength(1);
        expect(whole.series_errors ?? []).toEqual([]);

        await server.setFault("unfold-deadline=1");
        const cut = await read();
        expect(cut.data.some((o) => o.item.id === meeting.data.item.id)).toBe(
          true,
        );
        expect(cut.data.some((o) => o.series_id === id)).toBe(false);
        expect(
          (cut.series_errors ?? []).filter((e) => e.item_id === id),
        ).toHaveLength(1);
        expect(cut.expansion_incomplete).toBe(true);

        await server.clearFault("unfold-deadline");
        expect(
          (await read()).data.filter((o) => o.series_id === id),
        ).toHaveLength(1);
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a moved occurrence whose series the credential may not read", () => {
  let seeded = 0;
  async function seedMovedOccurrence(): Promise<{
    series: string;
    moved: string;
    seriesSource: string;
    movedSource: string;
    originalConfig: Record<string, unknown>;
    read: () => Promise<Row[]>;
    own: (rows: Row[]) => Row[];
  }> {
    seeded += 1;
    const current = await client.getConfig();
    expect(current.status, JSON.stringify(current.error)).toBe(200);
    // Putting it back is meant to overwrite what the test set, so it names no revision.
    const { enforcement_revision, ...originalConfig } = current.data as Record<
      string,
      unknown
    >;
    expect(enforcement_revision).toBeDefined();

    const writer = async (label: string): Promise<MarfaClient> => {
      const minted = await client.createKey({
        label: `${label}-${String(seeded)}`,
        source: `${ctx.source}-${label}-${String(seeded)}`,
        permissions: [],
        type_permissions: { "*": "write" },
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      trackKey(ctx, minted.data.id);
      return new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
    };
    const write = async (
      as: MarfaClient,
      properties: Record<string, unknown>,
    ): Promise<string> => {
      const r = await as.createItem({
        type: "core.event",
        properties: { title: `hidden series ${ctx.runId}`, ...properties },
      });
      expect(r.status, JSON.stringify(r.error)).toBe(201);
      trackItem(ctx, r.data.item.id);
      return r.data.item.id;
    };

    const hiding = await writer("hidden-series");
    const admitted = await writer("moved-occurrence");
    const series = await write(hiding, {
      starts_at: "2051-03-03T10:00:00.000Z",
      ends_at: "2051-03-03T11:00:00.000Z",
      recurrence: ["RRULE:FREQ=WEEKLY;COUNT=4"],
    });
    const moved = await write(admitted, {
      starts_at: "2051-03-12T10:00:00.000Z",
      ends_at: "2051-03-12T11:00:00.000Z",
      original_starts_at: "2051-03-10T10:00:00.000Z",
    });
    const edge = await client.createEdge({
      from_id: series,
      to_id: moved,
      edge_type: "parent-of",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);

    const read = async (): Promise<Row[]> =>
      window("2051-03-01T00:00:00Z", "2051-04-01T00:00:00Z");
    const own = (rows: Row[]) =>
      rows.filter((o) => o.item.id === moved || o.item.id === series);

    return {
      series,
      moved,
      seriesSource: `${ctx.source}-hidden-series-${String(seeded)}`,
      movedSource: `${ctx.source}-moved-occurrence-${String(seeded)}`,
      originalConfig,
      read,
      own,
    };
  }

  it("names no series a moved occurrence belongs to when the series is not readable", async () => {
    const { series, moved, movedSource, originalConfig, read, own } =
      await seedMovedOccurrence();

    try {
      // The witness: with no filter the exception carries its series and the
      // slot it left, and the series unfolds, so what is missing below is the
      // filter's doing.
      const before = own(await read());
      const shown = before.filter((o) => o.item.id === moved);
      expect(shown).toHaveLength(1);
      expect(shown[0]?.series_id).toBe(series);
      expect(shown[0]?.replaces).toBe("2051-03-10T10:00:00.000Z");
      expect(before.filter((o) => o.item.id === series)).toHaveLength(3);

      const set = await client.updateConfig({
        enforcement: {
          source_filter: {
            types: ["core.event"],
            sources: [movedSource],
          },
        },
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);

      const after = own(await read());
      expect(after.map((o) => o.item.id)).toEqual([moved]);
      expect(after[0]?.starts_at).toBe("2051-03-12T10:00:00.000Z");
      expect(after[0]).not.toHaveProperty("series_id");
      expect(after[0]).not.toHaveProperty("replaces");
    } finally {
      const restored = await client.updateConfig(originalConfig);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    }
  });

  it("leaves the slot a moved occurrence left empty only while the exception is readable", async () => {
    const { series, moved, seriesSource, originalConfig, read, own } =
      await seedMovedOccurrence();
    try {
      const set = await client.updateConfig({
        enforcement: {
          source_filter: {
            types: ["core.event"],
            sources: [seriesSource],
          },
        },
      });
      expect(set.status, JSON.stringify(set.error)).toBe(200);

      const after = own(await read());
      expect(after.map((o) => o.item.id)).toEqual([
        series,
        series,
        series,
        series,
      ]);
      expect(after.map((o) => o.starts_at)).toContain(
        "2051-03-10T10:00:00.000Z",
      );
      expect(after.some((o) => o.item.id === moved)).toBe(false);
    } finally {
      const restored = await client.updateConfig(originalConfig);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    }
  });
});
