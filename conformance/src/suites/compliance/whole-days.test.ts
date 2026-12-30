import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE, writerOf } from "../../utils/moved-clock.js";
import {
  conditionOf,
  dateIn,
  firstDate,
  OPERATORS,
  selects,
  standAt,
  WORDS,
  type Unit,
} from "../../utils/relative-dates.js";
import {
  DATED,
  FIELDS,
  NOW,
  READERS,
  TODAY,
  writeDated,
} from "../../utils/whole-days.js";

// A server of its own: its clock stands at a date years ahead.
let server: FreshServer;
let client: MarfaClient;
let names: Map<string, string>;

const TAG = "wholedays";
const UNITS = Object.keys(WORDS) as Unit[];

beforeAll(async () => {
  server = await bootFreshServer("whole-days", QUIET_SCHEDULE);
  client = writerOf(server);
  await standAt(server, NOW);
  names = await writeDated(client, TAG);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function listed(filter: string, time_zone?: string): Promise<string[]> {
  const r = await client.listItems({
    tags: [TAG],
    filter,
    limit: 200,
    ...(time_zone === undefined ? {} : { time_zone }),
  });
  expect(r.status, `${filter}: ${JSON.stringify(r.error)}`).toBe(200);
  return r.data.data.map((item) => names.get(item.id)!).sort();
}

describe("a value that names a whole day", () => {
  it.each(READERS)(
    "is on its own day in a filter for a reader in %s, beside a time on the reader's day",
    async (zone) => {
      expect(dateIn(zone, NOW)).toBe(TODAY);
      for (const field of FIELDS) {
        for (const unit of UNITS) {
          for (const away of [0, -1]) {
            for (const operator of OPERATORS) {
              const relative = { unit, away };
              const filter = conditionOf(
                `properties.${field}`,
                operator,
                relative,
              );
              const wanted = Object.entries(DATED)
                .filter(([, { means }]) =>
                  selects(means[field], operator, relative, zone, TODAY),
                )
                .map(([name]) => name)
                .sort();
              expect(
                await listed(filter, zone),
                `${filter} in ${zone}`,
              ).toEqual(wanted);
            }
          }
        }
      }
    },
  );

  it.each(["day", "week", "month", "year"] as const)(
    "is in the group of its own %s for every reader, beside a time in the reader's",
    async (bucket) => {
      for (const field of FIELDS) {
        const made = await client.createView({
          title: `By ${field}`,
          query: {
            types: ["core.event", "core.task", "core.note"],
            filter: `tags contains "${TAG}" AND properties.${field} exists`,
          },
          group: { by: `properties.${field}`, bucket },
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        for (const zone of [undefined, ...READERS]) {
          const counts = new Map<string, number>();
          for (const { means } of Object.values(DATED)) {
            const date = dateIn(zone ?? "UTC", means[field]);
            if (date === undefined) continue;
            const key = firstDate(date, bucket, 0);
            counts.set(key, (counts.get(key) ?? 0) + 1);
          }
          const wanted = [...counts.keys()]
            .sort()
            .map((key) => ({ key, count: counts.get(key) }));
          const groups = await client.listViewGroups(made.data.item.id, zone);
          expect(groups.status, JSON.stringify(groups.error)).toBe(200);
          expect(
            groups.data.groups,
            `${field} by ${bucket} in ${zone ?? "no zone"}`,
          ).toEqual(wanted);
        }
      }
    },
  );
});
