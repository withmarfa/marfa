import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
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
  firstDate,
  MOMENTS,
  OPERATORS,
  probesOf,
  seeded,
  standAt,
  WORDS,
  type Unit,
} from "../../utils/relative-dates.js";
import { requireBinary } from "./harness.js";

// A server of its own: its clock stands at dates years ahead.
let server: FreshServer;
let client: MarfaClient;
const stores: string[] = [];

const UNITS = Object.keys(WORDS) as Unit[];
const FAULT = process.env.MARFA_TEST_FAULT;

/** Stands the device's clock, which the store reads, where the server's stands. */
function deviceAt(now: string): void {
  const away = Date.parse(now) - Date.now();
  process.env.MARFA_TEST_FAULT = `clock-offset=${String(away)}`;
}

function deviceIn(timeZone?: string): CliDevice {
  const store = newStore("relative-dates");
  stores.push(store);
  return new CliDevice({
    binary: requireBinary(),
    store,
    url: server.apiUrl,
    key: server.workingKey,
    ...(timeZone === undefined ? {} : { timeZone }),
  });
}

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function idsFrom(device: CliDevice, args: string[]): Promise<string[]> {
  const answer = value(await device.attempt(args)) as {
    data: ({ id: string } | { item: { id: string } })[];
  };
  return answer.data
    .map((row) => ("item" in row ? row.item.id : row.id))
    .sort();
}

const listedHere = (
  device: CliDevice,
  tag: string,
  filter: string,
  zone?: string,
): Promise<string[]> =>
  idsFrom(device, [
    ...["items", "list", "--tag", tag, "--filter", filter],
    ...(zone === undefined ? [] : ["--time-zone", zone]),
  ]);

async function listedThere(
  tag: string,
  filter: string,
  time_zone: string,
): Promise<string[]> {
  const r = await client.listItems({
    tags: [tag],
    filter,
    time_zone,
    limit: 200,
  });
  expect(r.status, `${filter}: ${JSON.stringify(r.error)}`).toBe(200);
  return r.data.data.map((item) => item.id).sort();
}

beforeAll(async () => {
  server = await bootFreshServer("relative-dates-live", QUIET_SCHEDULE);
  client = writerOf(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(() => {
  if (FAULT === undefined) delete process.env.MARFA_TEST_FAULT;
  else process.env.MARFA_TEST_FAULT = FAULT;
});

afterAll(async () => {
  for (const store of stores)
    rmSync(dirname(store), { recursive: true, force: true });
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

describe("a relative date on a device", { retry: 0 }, () => {
  // The clock only moves forward, so the moments run once and in order.
  it.each(MOMENTS)(
    "selects what the server selects on $name",
    async (moment) => {
      const { zone, today } = moment;
      await standAt(server, moment.now);
      const tag = `when${randomUUID().replaceAll("-", "")}`;
      const held = await seeded(client, tag, probesOf(moment));
      const views = new Map<Unit, string>();
      for (const bucket of UNITS) {
        const made = await client.createView({
          title: `By ${bucket}`,
          query: {
            types: ["core.note"],
            filter: `tags contains "${tag}" AND properties.when lte ${WORDS[bucket]}`,
          },
          group: { by: "properties.when", bucket },
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        views.set(bucket, made.data.item.id);
      }
      const device = deviceIn();
      deviceAt(moment.now);
      value(await device.hydrate(["core.note", "system.view"], "all"));

      const fields = [
        "properties.when",
        "created_at",
        "updated_at",
        "occurred_at",
      ];
      const filters = UNITS.flatMap((unit) => [
        ...OPERATORS.map((operator) =>
          conditionOf("properties.when", operator, { unit, away: 0 }),
        ),
        ...fields.map((field) => conditionOf(field, "gt", { unit, away: -1 })),
      ]);
      const wrong: string[] = [];
      for (const filter of filters) {
        deviceAt(moment.now);
        const here = await listedHere(device, tag, filter, zone);
        const there = await listedThere(tag, filter, zone);
        if (JSON.stringify(here) !== JSON.stringify(there))
          wrong.push(
            `${filter}: ${String(here.length)} here, ${String(there.length)} there`,
          );
      }
      expect(wrong).toEqual([]);
      const due = await listedHere(
        device,
        tag,
        "properties.when eq today",
        zone,
      );
      expect(due.length).toBeGreaterThan(5);
      expect(due.length).toBeLessThan(held.size);
      expect(
        await idsFrom(device, [
          ...["search", tag, "--limit", "100", "--time-zone", zone],
          ...["--filter", "properties.when eq today"],
        ]),
      ).toEqual(due);

      for (const [bucket, id] of views) {
        const remote = await client.listViewItems(id, {
          limit: 100,
          time_zone: zone,
        });
        expect(remote.status, JSON.stringify(remote.error)).toBe(200);
        const ids = remote.data.data.map((item) => item.id).sort();
        expect(ids.length, bucket).toBeGreaterThan(0);
        expect(
          await idsFrom(device, [
            ...["items", "list", "--view", id, "--time-zone", zone],
          ]),
          bucket,
        ).toEqual(ids);
        const there = await client.listViewGroups(id, zone);
        const here = value(
          await device.attempt(["views", "groups", id, "--time-zone", zone]),
        ) as { data: { key: unknown; count: number }[] };
        expect(here.data, bucket).toEqual(there.data.groups);
        // The view ends with the unit that holds today, so its last group is today's.
        const on = await listedHere(
          device,
          tag,
          `properties.when eq ${WORDS[bucket]}`,
          zone,
        );
        const alone = on.filter((held_id) => !Array.isArray(held.get(held_id)));
        expect(here.data.at(-1), bucket).toEqual({
          key: firstDate(today, bucket, 0),
          count: alone.length,
        });
      }
    },
  );

  it("counts from today in the device's own zone when the caller names none, and in the zone a caller names", async () => {
    const now = "2032-03-09T23:30:00.000Z";
    await standAt(server, now);
    const tag = `when${randomUUID().replaceAll("-", "")}`;
    const held = await seeded(client, tag, {
      today: "2032-03-09",
      tomorrow: "2032-03-10",
    });
    const [today, tomorrow] = [...held.keys()];
    const view = await client.createView({
      title: "Due",
      query: { filter: `tags contains "${tag}" AND properties.when eq today` },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const filter = "properties.when eq today";
    for (const [timeZone, due] of [
      ["Europe/London", today],
      ["Asia/Kathmandu", tomorrow],
    ] as const) {
      const device = deviceIn(timeZone);
      deviceAt(now);
      value(await device.hydrate(["core.note", "system.view"], "all"));
      expect(await listedHere(device, tag, filter), timeZone).toEqual([due]);
      expect(
        await idsFrom(device, ["items", "list", "--view", view.data.item.id]),
        timeZone,
      ).toEqual([due]);
      expect(
        await idsFrom(device, ["search", tag, "--view", view.data.item.id]),
        timeZone,
      ).toEqual([due]);
      expect(
        await listedHere(device, tag, filter, "Asia/Kathmandu"),
        timeZone,
      ).toEqual([tomorrow]);

      const id = view.data.item.id;
      for (const args of [
        ["items", "list"],
        ["items", "list", "--view", id],
        ["search", tag],
        ["search", tag, "--view", id],
        ["views", "groups", id],
      ]) {
        const refused = await device.attempt([
          ...args,
          "--time-zone",
          "Mars/Olympus",
        ]);
        expect(refused.ok, args.join(" ")).toBe(false);
        if (!refused.ok) {
          expect(refused.refusal.code, args.join(" ")).toBe("invalid");
          expect(refused.refusal.raw, args.join(" ")).toContain("Mars/Olympus");
        }
        // The witness: the same read in a zone that exists.
        value(await device.attempt([...args, "--time-zone", "Europe/London"]));
      }
    }
  });
});
