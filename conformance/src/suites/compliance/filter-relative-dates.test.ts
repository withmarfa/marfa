import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
} from "../../utils/mcp.js";
import { DAY_MS, QUIET_SCHEDULE, writerOf } from "../../utils/moved-clock.js";
import {
  conditionOf,
  dateIn,
  firstDate,
  MOMENTS,
  OPERATORS,
  probesOf,
  seeded,
  selects,
  standAt,
  WORDS,
  type Relative,
  type Unit,
} from "../../utils/relative-dates.js";
import { endedExport, HOLD, startExport } from "../../utils/transfers.js";

// A server of its own: its clock stands at dates years ahead.
let server: FreshServer;
let client: MarfaClient;
let runs = 0;

const enc = encodeURIComponent;
const UNITS = Object.keys(WORDS) as Unit[];
const LONDON = "Europe/London";
const KATHMANDU = "Asia/Kathmandu";
/** Half an hour before midnight in London, when it is already the next day in Kathmandu. */
const EVENING = "2032-03-09T23:30:00.000Z";
const TODAY = "2032-03-09";

const freshTag = (): string => `when${randomUUID().replaceAll("-", "")}`;

beforeAll(async () => {
  server = await bootFreshServer("filter-relative-dates", QUIET_SCHEDULE);
  client = writerOf(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function listed(
  tag: string,
  filter: string,
  time_zone?: string,
): Promise<string[]> {
  const r = await client.listItems({
    tags: [tag],
    filter,
    limit: 200,
    ...(time_zone === undefined ? {} : { time_zone }),
  });
  expect(r.status, `${filter}: ${JSON.stringify(r.error)}`).toBe(200);
  return r.data.data.map((item) => item.id).sort();
}

/** The evening after the last one, all of them before London's clocks go forward on 28 March. */
async function nextEvening(): Promise<{ today: string; tomorrow: string }> {
  runs += 1;
  const now = new Date(Date.parse(EVENING) + runs * DAY_MS);
  await standAt(server, now.toISOString());
  const today = now.toISOString().slice(0, 10);
  return { today, tomorrow: firstDate(today, "day", 1) };
}

const PAST_MIDNIGHT_MS = 3_600_000;

describe("the day a relative date names", { retry: 0 }, () => {
  // The clock only moves forward, so the moments run once and in order.
  it.each(MOMENTS)(
    "selects by the reader's calendar on $name",
    async (moment) => {
      const { zone, today } = moment;
      await standAt(server, moment.now);
      expect(dateIn(zone, moment.now)).toBe(today);
      expect(dateIn(zone, moment.begins)).toBe(today);
      expect(dateIn(zone, moment.ends)).toBe(firstDate(today, "day", 1));

      const tag = freshTag();
      const held = await seeded(client, tag, probesOf(moment));
      const wanted = (
        relative: Relative,
        operator: (typeof OPERATORS)[number],
      ) =>
        [...held]
          .filter(([, value]) =>
            selects(value, operator, relative, zone, today),
          )
          .map(([id]) => id)
          .sort();
      const wrong: string[] = [];
      for (const unit of UNITS) {
        for (const away of [0, -1, 1]) {
          for (const operator of OPERATORS) {
            const relative = { unit, away };
            const filter = conditionOf("properties.when", operator, relative);
            const answered = await listed(tag, filter, zone);
            const expected = wanted(relative, operator);
            if (JSON.stringify(answered) !== JSON.stringify(expected)) {
              const names = (ids: string[]) => ids.map((id) => held.get(id));
              wrong.push(
                `${filter}: ${JSON.stringify(names(answered))} for ${JSON.stringify(names(expected))}`,
              );
            }
          }
        }
      }
      expect(wrong).toEqual([]);
      expect(wanted({ unit: "day", away: 0 }, "eq")).toHaveLength(5);

      for (const bucket of UNITS) {
        const view = await client.createView({
          title: `By ${bucket}`,
          query: { types: ["core.note"], filter: `tags contains "${tag}"` },
          group: { by: "properties.when", bucket },
        });
        expect(view.status, JSON.stringify(view.error)).toBe(201);
        const groups = await client.listViewGroups(view.data.item.id, zone);
        expect(groups.status, JSON.stringify(groups.error)).toBe(200);
        const group = groups.data.groups.find(
          ({ key }) => key === firstDate(today, bucket, 0),
        );
        const on = await listed(
          tag,
          `properties.when eq ${WORDS[bucket]}`,
          zone,
        );
        // A group reads a list as no date, where a filter reads its members.
        const alone = on.filter((id) => !Array.isArray(held.get(id)));
        expect(group?.count, bucket).toBe(alone.length);
      }
    },
  );

  it("reads created_at, updated_at and an own time that falls back to created_at by the reader's day", async () => {
    const { today } = await nextEvening();
    const tag = freshTag();
    const make = async (occurred_at?: string): Promise<string> => {
      const made = await client.createItem({
        type: "core.note",
        tags: [tag],
        properties: { title: "An item", body: tag },
        ...(occurred_at === undefined ? {} : { occurred_at }),
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item.id;
    };
    const evening = await make();
    const dated = await make(`${firstDate(today, "day", -40)}T12:00:00Z`);
    await server.advanceClock(PAST_MIDNIGHT_MS);
    const night = await make();
    const changed = await client.getItem(evening);
    expect(
      (
        await client.updateItem(evening, {
          version: changed.data.item.version,
          properties: { title: "Changed" },
        })
      ).status,
    ).toBe(200);

    const sorted = (...ids: string[]): string[] => ids.sort();
    for (const [filter, zone, ids] of [
      ["created_at eq today", LONDON, [night]],
      ["created_at eq today-1", LONDON, [evening, dated]],
      ["created_at eq today", KATHMANDU, [evening, dated, night]],
      ["created_at neq today", LONDON, [evening, dated]],
      ["updated_at gte today", LONDON, [evening, night]],
      ["updated_at lt today", LONDON, [dated]],
      ["updated_at gt today-1", LONDON, [evening, night]],
      ["occurred_at eq today", LONDON, [night]],
      ["occurred_at gt today-7", LONDON, [evening, night]],
      ["occurred_at lt this_month", LONDON, [dated]],
    ] as const) {
      expect(await listed(tag, filter, zone), `${filter} in ${zone}`).toEqual(
        sorted(...ids),
      );
    }
  });

  it("counts from today in UTC where the request names no zone", async () => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    const held = await seeded(client, tag, { today, tomorrow });
    const [now, next] = [...held.keys()];
    expect(await listed(tag, "properties.when eq today")).toEqual([now]);
    expect(await listed(tag, "properties.when eq today", "UTC")).toEqual([now]);
    expect(await listed(tag, "properties.when eq today", KATHMANDU)).toEqual([
      next,
    ]);
  });

  it("reads a quoted date as its midnight in UTC beside a relative date, alone and in one list", async () => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    const held = await seeded(client, tag, {
      date: today,
      noon: `${today}T12:00:00Z`,
      midnight: `${tomorrow}T00:00:00Z`,
      later: `${tomorrow}T09:00:00Z`,
    });
    const named = (ids: string[]) =>
      ids.map((id) => String(held.get(id))).sort();
    const noon = `${today}T12:00:00Z`;
    const midnight = `${tomorrow}T00:00:00Z`;
    for (const [filter, values] of [
      [`properties.when eq "${today}"`, [today]],
      ["properties.when eq today", [today, noon]],
      [`properties.when in [today, "${tomorrow}"]`, [today, noon, midnight]],
      [
        `properties.when gte today AND properties.when lte "${tomorrow}"`,
        [today, noon, midnight],
      ],
      [
        `(properties.when gt today OR properties.when eq "${noon}") AND created_at eq today`,
        [noon, midnight, `${tomorrow}T09:00:00Z`],
      ],
    ] as const) {
      expect(named(await listed(tag, filter, LONDON)), filter).toEqual(
        [...values].sort(),
      );
    }
  });

  it("finds a date past the year 9999 or before the year 0000 after or before every value", async () => {
    await nextEvening();
    const tag = freshTag();
    const held = await seeded(client, tag, {
      first: "0000-01-01",
      last: "9999-12-31",
      instant: "9999-12-31T23:59:59.999Z",
      words: "soon",
    });
    const dated = [...held.keys()].slice(0, 3).sort();
    for (const zone of [LONDON, "Pacific/Kiritimati", "Pacific/Pago_Pago"]) {
      for (const field of ["properties.when", "created_at"]) {
        const every = field === "created_at" ? [...held.keys()].sort() : dated;
        for (const [condition, ids] of [
          ["lt this_year+9999", every],
          ["gt this_year-9999", every],
          ["gt this_year+9999", []],
          ["lte this_year-9999", []],
          ["eq this_month+9999", []],
        ] as const) {
          expect(
            await listed(tag, `${field} ${condition}`, zone),
            `${field} ${condition} in ${zone}`,
          ).toEqual(ids);
        }
      }
    }
  });
});

interface Answer {
  status: number;
  error?: {
    error: { code: string; message: string; details?: unknown };
  } | null;
}

/** What a refusal says of the filter, which a view's names among its settings. */
function saidOf(answer: Answer): string {
  const { message, details } = answer.error!.error;
  const { errors } = (details ?? {}) as { errors?: { message: string }[] };
  return errors?.[0]?.message ?? message;
}

interface Door {
  name: string;
  /** The IDs it selects, or how many where it names none. */
  read(filter: string, zone?: string): Promise<Answer & { found?: unknown }>;
}

/** Every door that reads a `filter`, over the items that carry `tag`. */
function doors(tag: string): Door[] {
  const zoned = (zone?: string) =>
    zone === undefined ? "" : `&time_zone=${enc(zone)}`;
  const ids = (rows: { id: string }[]) => rows.map((row) => row.id).sort();
  const get = async <T>(path: string, found: (body: T) => unknown) => {
    const r = await client.rawRequest<T>(path);
    return { ...r, found: r.status === 200 ? found(r.data) : undefined };
  };
  const view = async (filter: string, group?: object) => {
    const made = await client.createView({
      title: "A view of dates",
      query: { filter, types: ["core.note"] },
      ...(group === undefined ? {} : { group }),
    });
    return made;
  };
  return [
    {
      name: "GET /items",
      read: (filter, zone) =>
        get<{ data: { id: string }[] }>(
          `/items?tags=${tag}&filter=${enc(filter)}${zoned(zone)}`,
          (body) => ids(body.data),
        ),
    },
    {
      name: "GET /items/stats",
      read: (filter, zone) =>
        get<Record<string, number>>(
          `/items/stats?tags=${tag}&filter=${enc(filter)}${zoned(zone)}`,
          (body) => body.active ?? 0,
        ),
    },
    {
      name: "GET /search",
      read: (filter, zone) =>
        get<{ data: { item: { id: string } }[] }>(
          `/search?q=${tag}&filter=${enc(filter)}${zoned(zone)}`,
          (body) => ids(body.data.map((hit) => hit.item)),
        ),
    },
    {
      name: "GET /views/{id}/items",
      read: async (filter, zone) => {
        const made = await view(`tags contains "${tag}" AND (${filter})`);
        if (made.status !== 201) return made;
        return get<{ data: { id: string }[] }>(
          `/views/${made.data.item.id}/items?limit=50${zoned(zone)}`,
          (body) => ids(body.data),
        );
      },
    },
    {
      name: "GET /views/{id}/groups",
      read: async (filter, zone) => {
        const made = await view(`tags contains "${tag}" AND (${filter})`, {
          by: "type",
        });
        if (made.status !== 201) return made;
        return get<{ groups: { count: number }[] }>(
          `/views/${made.data.item.id}/groups?${zoned(zone).slice(1)}`,
          (body) => body.groups[0]?.count ?? 0,
        );
      },
    },
    {
      name: "POST /items/bulk-actions",
      read: async (filter, time_zone) => {
        const r = await client.rawRequest<{ ids: string[] }>(
          "/items/bulk-actions",
          {
            method: "POST",
            body: {
              action: "update_tags",
              add: ["never"],
              dry_run: true,
              filter: {
                tags: [tag],
                filter,
                ...(time_zone === undefined ? {} : { time_zone }),
              },
            },
          },
        );
        return {
          ...r,
          found: r.status === 200 ? r.data.ids.sort() : undefined,
        };
      },
    },
  ];
}

describe("the doors that read a relative date", () => {
  it("counts from today in the zone the request names, at every door that reads a filter", async () => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    const held = await seeded(client, tag, {
      today,
      late: `${today}T23:45:00Z`,
      tomorrow,
    });
    const [first, late, next] = [...held.keys()];
    const inLondon = [first, late].sort();
    const inKathmandu = [late, next].sort();
    expect(inLondon).not.toEqual(inKathmandu);
    for (const door of doors(tag)) {
      for (const [zone, ids] of [
        [LONDON, inLondon],
        [KATHMANDU, inKathmandu],
        [undefined, inLondon],
      ] as const) {
        const answer = await door.read("properties.when eq today", zone);
        const said = `${door.name} in ${zone}: ${JSON.stringify(answer.error)}`;
        expect(answer.status, said).toBe(200);
        expect([ids, ids.length], said).toContainEqual(answer.found);
      }
    }

    const mcp = await connectMcp(server.apiUrl, server.workingKey);
    try {
      for (const more of [{}, { query: tag }]) {
        for (const [time_zone, ids] of [
          [LONDON, inLondon],
          [KATHMANDU, inKathmandu],
        ] as const) {
          const answer = toolResult(
            await callTool(mcp, "marfa_find", {
              tags: [tag],
              filter: "properties.when eq today",
              time_zone,
              ...more,
            }),
          ) as { items: { id: string }[] };
          expect(answer.items.map((item) => item.id).sort()).toEqual(ids);
        }
      }
      const refused = toolError(
        await callTool(mcp, "marfa_find", {
          tags: [tag],
          time_zone: "Mars/Olympus",
        }),
      );
      expect(refused.code).toBe("validation_error");
      expect(JSON.stringify(refused)).toContain("time_zone");
    } finally {
      await mcp.close();
    }

    const filter = `tags contains "${tag}" AND properties.when eq today`;
    const view = await client.createView({ title: "Due", query: { filter } });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const schema = await connectMcp(
      server.apiUrl,
      server.workingKey,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      for (const selection of [
        { type: "core.note", filter },
        { view: view.data.item.id },
      ]) {
        for (const [time_zone, titles] of [
          [LONDON, ["late", "today"]],
          [KATHMANDU, ["late", "tomorrow"]],
        ] as const) {
          const answer = toolResult(
            await callTool(schema, "marfa_export", {
              ...selection,
              format: "json",
              time_zone,
            }),
          ) as { file: { content: string } };
          const rows = JSON.parse(answer.file.content) as { title: string }[];
          expect(
            rows.map((row) => row.title).sort(),
            `${Object.keys(selection).join()} in ${time_zone}`,
          ).toEqual(titles);
        }
      }
    } finally {
      await schema.close();
    }
  });

  it("refuses a time zone that is not an IANA name, whether or not the filter needs one", async () => {
    const tag = freshTag();
    await seeded(client, tag, { one: TODAY });
    for (const door of doors(tag)) {
      for (const filter of ["properties.when lt today", "tags exists"]) {
        for (const zone of ["Mars/Olympus", "europe/london", "+01:00"]) {
          const answer = await door.read(filter, zone);
          const said = `${door.name} ${filter} in ${zone}: ${JSON.stringify(answer.error)}`;
          expect(answer.status, said).toBe(400);
          expect(answer.error?.error.code, said).toBe("validation_error");
          expect(JSON.stringify(answer.error?.error.details), said).toContain(
            "time_zone",
          );
        }
        // The witness: the same request in a zone that exists.
        expect((await door.read(filter, LONDON)).status).toBe(200);
      }
    }
    for (const input of [
      { type: "core.note", filter: "tags exists" },
      { type: "core.note" },
    ]) {
      const refused = await client.createExport({
        ...input,
        format: "json",
        time_zone: "Mars/Olympus",
      });
      expect(refused.status).toBe(400);
      expect(refused.error?.error.details).toMatchObject({
        field: "export.time_zone",
      });
    }
  });

  it("refuses every other spelling of a relative date, showing the form to write", async () => {
    const tag = freshTag();
    await seeded(client, tag, { one: TODAY });
    for (const value of [
      "today - 7",
      "today -7",
      "today 7",
      "today-",
      "today-07",
      "today-10000",
      "today-7d",
      "today-1.5",
      "Today",
      "TODAY",
      "this_day",
      "tomorrow",
      "yesterday",
      "now",
      "[today -7]",
      "[tomorrow]",
    ]) {
      const operator = value.startsWith("[") ? "in" : "gt";
      for (const door of doors(tag)) {
        const answer = await door.read(`properties.when ${operator} ${value}`);
        const said = `${door.name} ${value}: ${JSON.stringify(answer.error)}`;
        expect(answer.status, said).toBe(400);
        expect(answer.error?.error.code, said).toBe("validation_error");
        const words = "today, this_week, this_month or this_year";
        expect(saidOf(answer), said).toContain(words);
        expect(saidOf(answer), said).toContain("today-7");
        const advice = saidOf(answer).split(words)[0];
        expect(advice, said).not.toContain("double quotes");
      }
    }
  });

  it("refuses a relative date in quotes where text would select the wrong items, saying to write it without them", async () => {
    const tag = freshTag();
    await seeded(client, tag, { one: TODAY });
    for (const [quoted, bare] of [
      ['properties.when lt "today"', "properties.when lt today"],
      ['properties.when gte "this_week-1"', "properties.when gte this_week-1"],
      ['type gt "this_year"', undefined],
      ['created_at eq "today"', "created_at eq today"],
      ['updated_at neq "this_month+1"', "updated_at neq this_month+1"],
      ['updated_at contains "today"', undefined],
      ['occurred_at in ["2031-01-01", "today"]', "occurred_at in [today]"],
    ] as const) {
      for (const door of doors(tag)) {
        const answer = await door.read(quoted);
        const said = `${door.name} ${quoted}: ${JSON.stringify(answer.error)}`;
        expect(answer.status, said).toBe(400);
        expect(answer.error?.error.code, said).toBe("validation_error");
        expect(saidOf(answer), said).toContain("without quotes");
        // The witness: the date as the refusal says to write it.
        if (bare !== undefined)
          expect((await door.read(bare)).status, bare).toBe(200);
      }
    }
  });

  it("reads a relative date in quotes as text where a property can hold the word", async () => {
    const tag = freshTag();
    const held = await seeded(client, tag, { word: "today", date: TODAY });
    const [word, date] = [...held.keys()];
    for (const [filter, id] of [
      ['properties.when eq "today"', word],
      ['properties.when neq "today"', date],
      ['properties.when in ["today", "tomorrow"]', word],
      ['properties.when contains "today"', word],
      ['properties.when starts_with "today"', word],
    ] as const) {
      for (const door of doors(tag)) {
        const answer = await door.read(filter);
        const said = `${door.name} ${filter}: ${JSON.stringify(answer.error)}`;
        expect(answer.status, said).toBe(200);
        expect([[id], 1], said).toContainEqual(answer.found);
      }
    }
  });

  it("refuses a relative date on a field that holds no date, and with contains and starts_with", async () => {
    const tag = freshTag();
    await seeded(client, tag, { one: TODAY });
    for (const condition of [
      "type eq today",
      "state neq today",
      "tier eq today",
      "source eq this_week",
      "source_id gt today",
      "id lt today",
      "version gt today-7",
      "tags contains today",
      "tags in [today]",
      "status_group eq today",
      "part eq today",
      "edge[references] eq today",
      "backref[references] eq today",
      "properties.dates.value eq today",
      "properties.when contains today",
      "properties.when starts_with this_year",
      "updated_at contains today",
      "created_at starts_with this_month-1",
    ]) {
      for (const door of doors(tag)) {
        const answer = await door.read(condition);
        const said = `${door.name} ${condition}: ${JSON.stringify(answer.error)}`;
        expect(answer.status, said).toBe(400);
        expect(answer.error?.error.code, said).toBe("validation_error");
        expect(JSON.stringify(answer.error), said).toContain(
          "date relative to today",
        );
      }
    }
  });
});

interface Walk {
  name: string;
  page(
    cursor?: string,
    zone?: string,
  ): Promise<{
    status: number;
    ids: string[];
    next?: string;
    error: unknown;
  }>;
}

function walks(tag: string, view: string): Walk[] {
  const filter = "properties.when eq today";
  const paged = (path: string): Walk["page"] => {
    return async (cursor, zone = LONDON) => {
      const r = await client.rawRequest<{
        data: ({ id: string } | { item: { id: string } })[];
        next_cursor: string | null;
      }>(
        `${path}&limit=2&time_zone=${enc(zone)}${cursor === undefined ? "" : `&cursor=${cursor}`}`,
      );
      const rows = r.status === 200 ? r.data.data : [];
      return {
        status: r.status,
        ids: rows.map((row) => ("item" in row ? row.item.id : row.id)),
        next: r.status === 200 ? (r.data.next_cursor ?? undefined) : undefined,
        error: r.error,
      };
    };
  };
  const items = `/items?tags=${tag}&filter=${enc(filter)}`;
  const search = `/search?q=${tag}&filter=${enc(filter)}`;
  return [
    { name: "GET /items", page: paged(items) },
    {
      name: "GET /items by a property",
      page: paged(`${items}&sort=properties.title`),
    },
    { name: "GET /search", page: paged(search) },
    {
      name: "GET /search by a time",
      page: paged(`${search}&sort=created_at`),
    },
    { name: "GET /views/{id}/items", page: paged(`/views/${view}/items?`) },
  ];
}

describe("a relative date that outlives its day", { retry: 0 }, () => {
  // Each test crosses a midnight, which a second run could not cross again.
  it("keeps the first page's date through a walk across midnight, and refuses a page in another zone", async () => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    const values: Record<string, unknown> = {};
    for (let at = 0; at < 5; at++) values[`today ${String(at)}`] = today;
    for (let at = 0; at < 3; at++) values[`next ${String(at)}`] = tomorrow;
    const held = await seeded(client, tag, values);
    const due = [...held]
      .filter(([, value]) => value === today)
      .map(([id]) => id)
      .sort();
    const view = await client.createView({
      title: "Today's",
      query: { filter: `tags contains "${tag}" AND properties.when eq today` },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);

    const all = walks(tag, view.data.item.id);
    const firsts = new Map<string, Awaited<ReturnType<Walk["page"]>>>();
    for (const walk of all) {
      const first = await walk.page();
      expect(first.status, `${walk.name}: ${JSON.stringify(first.error)}`).toBe(
        200,
      );
      expect(first.ids, walk.name).toHaveLength(2);
      firsts.set(walk.name, first);
    }
    await server.advanceClock(PAST_MIDNIGHT_MS);
    for (const walk of all) {
      const seen = [...firsts.get(walk.name)!.ids];
      let cursor = firsts.get(walk.name)!.next;
      const elsewhere = await walk.page(cursor, KATHMANDU);
      expect(elsewhere.status, walk.name).toBe(400);
      expect(elsewhere.error, walk.name).toMatchObject({
        error: { code: "validation_error", details: { field: "cursor" } },
      });
      while (cursor !== undefined) {
        const page = await walk.page(cursor);
        expect(page.status, `${walk.name}: ${JSON.stringify(page.error)}`).toBe(
          200,
        );
        seen.push(...page.ids);
        cursor = page.next;
      }
      expect(seen.sort(), walk.name).toEqual(due);
      // The witness: a walk that starts now reads the new day.
      const fresh = await walk.page();
      expect(held.get(fresh.ids[0]!), walk.name).toBe(tomorrow);
    }
  });

  it("settles the date of a bulk action when it is asked for, not when its job runs", async (context) => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    const held = await seeded(client, tag, { today, tomorrow });
    const [due, next] = [...held.keys()];
    await server.setFault("hold:bulk-job:claimed");
    const queued = await client.rawRequest<{ id: string; matched: number }>(
      "/items/bulk-actions",
      {
        method: "POST",
        body: {
          action: "update_tags",
          add: ["done"],
          filter: {
            tags: [tag],
            filter: "properties.when eq today",
            time_zone: LONDON,
          },
        },
      },
    );
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    expect(queued.data.matched).toBe(1);
    await server.waitForHold("hold:bulk-job:claimed", context.signal);
    await server.advanceClock(PAST_MIDNIGHT_MS);
    // The witness: the same filter now selects the other item.
    expect(await listed(tag, "properties.when eq today", LONDON)).toEqual([
      next,
    ]);
    await server.clearFault("hold:bulk-job:claimed");
    const job = await client.pollBulkActionToTerminal(
      queued.data.id,
      context.signal,
    );
    expect(job.succeeded).toBe(1);
    expect(await listed(tag, 'tags contains "done"')).toEqual([due]);
  });

  it("settles the date of an export when it is asked for, of a filter and of a view", async (context) => {
    const { today, tomorrow } = await nextEvening();
    const tag = freshTag();
    await seeded(client, tag, { today, tomorrow });
    const filter = `tags contains "${tag}" AND properties.when eq today`;
    const view = await client.createView({ title: "Due", query: { filter } });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const asked = [{ type: "core.note", filter }, { view: view.data.item.id }];
    const titles = async (id: string): Promise<unknown[]> => {
      const ended = await endedExport(client, id, context.signal);
      expect(ended.phase, JSON.stringify(ended)).toBe("completed");
      const file = await client.getTransferFile(id);
      const rows = JSON.parse(new TextDecoder().decode(file.data)) as {
        title: unknown;
      }[];
      return rows.map((row) => row.title);
    };
    await server.setFault(HOLD.claimed);
    const early: string[] = [];
    for (const input of asked) {
      const started = await startExport(client, {
        ...input,
        format: "json",
        time_zone: LONDON,
      });
      early.push(started.id);
    }
    await server.waitForHold(HOLD.claimed, context.signal);
    const read = await client.getExport(early[0]!);
    expect(read.data).toMatchObject({ export: { time_zone: LONDON } });
    await server.advanceClock(PAST_MIDNIGHT_MS);
    await server.clearFault(HOLD.claimed);
    for (const id of early) expect(await titles(id)).toEqual(["today"]);
    // The witness: an export asked for now reads the new day.
    for (const input of asked) {
      const late = await startExport(client, {
        ...input,
        format: "json",
        time_zone: LONDON,
      });
      expect(await titles(late.id)).toEqual(["tomorrow"]);
    }
  });
});
