import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE, writerOf } from "../../utils/moved-clock.js";
import {
  conditionOf,
  dateIn,
  OPERATORS,
  selects,
  standAt,
} from "../../utils/relative-dates.js";
import {
  DATED,
  FIELDS,
  NOW,
  READERS,
  TODAY,
  writeDated,
} from "../../utils/whole-days.js";
import { requireBinary } from "./harness.js";

// A server of its own: its clock stands at a date years ahead.
let server: FreshServer;
let client: MarfaClient;
let device: CliDevice;
let names: Map<string, string>;
const store = newStore("whole-days");

const TAG = "wholedays";
const TYPES = ["core.event", "core.task", "core.note"];
const FAULT = process.env.MARFA_TEST_FAULT;

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

beforeAll(async () => {
  server = await bootFreshServer("whole-days-live", QUIET_SCHEDULE);
  client = writerOf(server);
  await standAt(server, NOW);
  names = await writeDated(client, TAG);
  device = new CliDevice({
    binary: requireBinary(),
    store,
    url: server.apiUrl,
    key: server.workingKey,
  });
}, FRESH_SERVER_TIMEOUT_MS);

/** Stands the device's clock, which the store reads, where the server's stands. */
function deviceAt(now: string): void {
  const away = Date.parse(now) - Date.now();
  process.env.MARFA_TEST_FAULT = `clock-offset=${String(away)}`;
}

afterEach(() => {
  if (FAULT === undefined) delete process.env.MARFA_TEST_FAULT;
  else process.env.MARFA_TEST_FAULT = FAULT;
});

afterAll(async () => {
  rmSync(dirname(store), { recursive: true, force: true });
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

it("keeps a whole day on its own day in a copy's groups and filters, as the server does", async () => {
  const views: { id: string; name: string }[] = [];
  for (const field of FIELDS) {
    for (const bucket of ["day", "week", "month", "year"]) {
      const name = `${field} by ${bucket}`;
      const made = await client.createView({
        title: name,
        query: {
          types: TYPES,
          filter: `tags contains "${TAG}" AND properties.${field} exists`,
        },
        group: { by: `properties.${field}`, bucket },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      views.push({ id: made.data.item.id, name });
    }
  }
  value(await device.hydrate([...TYPES, "system.view"], "all"));

  for (const zone of READERS) {
    expect(dateIn(zone, NOW)).toBe(TODAY);
    for (const { id, name } of views) {
      const there = await client.listViewGroups(id, zone);
      expect(there.status, JSON.stringify(there.error)).toBe(200);
      const here = value(
        await device.attempt(["views", "groups", id, "--time-zone", zone]),
      ) as { data: unknown };
      expect(here.data, `${name} in ${zone}`).toEqual(there.data.groups);
    }
    for (const field of FIELDS) {
      for (const unit of ["day", "week"] as const) {
        for (const operator of OPERATORS) {
          const relative = { unit, away: 0 };
          const filter = conditionOf(`properties.${field}`, operator, relative);
          deviceAt(NOW);
          const answer = value(
            await device.attempt([
              ...["items", "list", "--tag", TAG, "--filter", filter],
              ...["--time-zone", zone],
            ]),
          ) as { data: { id: string }[] };
          expect(
            answer.data.map((item) => names.get(item.id)).sort(),
            `${filter} in ${zone}`,
          ).toEqual(
            Object.entries(DATED)
              .filter(([, { means }]) =>
                selects(means[field], operator, relative, zone, TODAY),
              )
              .map(([name]) => name)
              .sort(),
          );
        }
      }
    }
  }
});
