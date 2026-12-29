import { afterAll, beforeAll, expect, it } from "vitest";
import { dateIn, firstDate } from "../../utils/relative-dates.js";
import { answers } from "../../device/marfa-answers.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import { cleanup, trackItem, trackType, trackView } from "../../utils/setup.js";
import { cliContext, unique } from "./harness.js";
import type { Cli, CliContext, ItemEnvelope } from "./harness.js";

/** Never on one date at once: their clocks stand 25 hours apart. */
const ZONES = ["Pacific/Kiritimati", "Pacific/Pago_Pago"];

let c: CliContext;
let tag: string;
let view: string;

const now = (zone: string): string =>
  dateIn(zone, new Date().toISOString()) ?? "";

beforeAll(async () => {
  c = await cliContext("time-zone");
  tag = unique("zone");
  const today = now("UTC");
  for (const away of [-2, -1, 0, 1, 2]) {
    const when = firstDate(today, "day", away);
    const made = await c.cli.json<ItemEnvelope>([
      ...["items", "create", "--type", "core.note", "--tag", tag],
      ...["--properties", JSON.stringify({ title: when, body: tag, when })],
    ]);
    trackItem(c.ctx, made.item.id);
  }
  const saved = await c.cli.json<ItemEnvelope>([
    ...["views", "create", "--title", "Due", "--query"],
    JSON.stringify({
      types: ["core.note"],
      filter: `tags contains "${tag}" AND properties.when eq today`,
    }),
    ...["--group", JSON.stringify({ by: "properties.when", bucket: "day" })],
  ]);
  view = saved.item.id;
  trackView(c.ctx, view);
});

afterAll(async () => {
  if (c) await cleanup(c.ctx);
});

interface Row {
  id: string;
  properties: { title: string };
}

/** Holds `read` to the date in `zone`, which may change while the command runs. */
async function onToday(
  zone: string,
  what: string,
  read: () => Promise<unknown>,
): Promise<void> {
  const before = now(zone);
  const answer = await read();
  expect([[before], [now(zone)]], `${what} in ${zone}`).toContainEqual(answer);
}

const FILTER = ["--filter", "properties.when eq today"];

/** Holds what each command reads to the date in `zone`, whether `cli` stands in it or `at` names it. */
async function readsToday(
  cli: Cli,
  zone: string,
  at: string[] = [],
): Promise<void> {
  await onToday(zone, "items list", async () => {
    const page = await cli.json<{ data: Row[] }>([
      ...["items", "list", "--tag", tag, ...FILTER, ...at],
    ]);
    return page.data.map((row) => row.properties.title);
  });
  await onToday(zone, "search", async () => {
    const page = await cli.json<{ data: { item: Row }[] }>([
      ...["search", tag, ...FILTER, ...at],
    ]);
    return page.data.map((hit) => hit.item.properties.title);
  });
  await onToday(zone, "views items", async () => {
    const page = await cli.json<{ data: Row[] }>([
      ...["views", "items", view, ...at],
    ]);
    return page.data.map((row) => row.properties.title);
  });
  await onToday(zone, "views groups", async () => {
    const read = await cli.json<{ groups: { key: string }[] }>([
      ...["views", "groups", view, ...at],
    ]);
    return read.groups.map((group) => group.key);
  });
  await onToday(zone, "items bulk-action", async () => {
    const dry = await cli.json<{ ids: string[] }>([
      ...["items", "bulk-action", "tags", "--add", "never", "--dry-run"],
      ...["--tag", tag, ...FILTER, ...at],
    ]);
    const titles: string[] = [];
    for (const id of dry.ids) {
      const read = await cli.json<ItemEnvelope>(["items", "get", id]);
      titles.push(String(read.item.properties.title));
    }
    return titles;
  });
  const within = `tags contains "${tag}" AND properties.when eq today`;
  for (const selection of [
    ["--type", "core.note", "--filter", within],
    ["--view", view],
  ]) {
    await onToday(zone, `items export ${selection[0]!}`, async () => {
      const run = await cli.run([
        ...["items", "export", ...selection, "--format", "json", ...at],
      ]);
      expect(run.code, run.stderr).toBe(0);
      const rows = JSON.parse(run.stdout) as { title: string }[];
      return rows.map((row) => row.title);
    });
  }
}

it("reads a relative date in the zone each command names", async () => {
  const elsewhere = c.cli.withEnv({ TZ: ZONES[0] });
  for (const zone of ZONES)
    await readsToday(elsewhere, zone, ["--time-zone", zone]);
});

it("counts from today in the machine's own zone where no command names one", async () => {
  for (const zone of ZONES) await readsToday(c.cli.withEnv({ TZ: zone }), zone);
});

it("groups rows by the day in the machine's own zone, and in the zone the command names", async () => {
  const type = `user.${unique("zone-ledger")}`;
  await c.cli.json([
    ...["types", "register", "--body"],
    JSON.stringify({
      id: type,
      fields: { title: { type: "string" } },
      tables: { visits: { columns: { at: { type: "datetime" } } } },
    }),
  ]);
  trackType(c.ctx, type);
  const made = await c.cli.json<ItemEnvelope>([
    ...["items", "create", "--type", type, "--prop", "title=Visits"],
  ]);
  trackItem(c.ctx, made.item.id);
  const values = JSON.stringify({ at: "2031-06-15T12:00:00Z" });
  await c.cli.json([
    ...["rows", "put", made.item.id, "visits", "--values", values],
  ]);
  const days = async (cli: Cli, ...at: string[]): Promise<string[]> => {
    const read = await cli.json<{ groups: { key: string }[] }>([
      ...["rows", "groups", made.item.id, "visits"],
      ...["--group", "values.at:day", ...at],
    ]);
    return read.groups.map((group) => group.key);
  };
  const [ahead, behind] = ZONES.map((TZ) => c.cli.withEnv({ TZ }));
  expect(await days(ahead!)).toEqual(["2031-06-16"]);
  expect(await days(behind!)).toEqual(["2031-06-15"]);
  expect(await days(behind!, "--time-zone", ZONES[0]!)).toEqual(["2031-06-16"]);
  expect(await days(ahead!, "--time-zone", "UTC")).toEqual(["2031-06-15"]);
});

it("sends no time zone where nothing it sends counts from today", async () => {
  const [zone] = ZONES;
  const server = await ScriptedServer.start();
  // Refused, because a command waits for what a server at fault answers later.
  const refused = answers.validation("filter", "refused");
  for (const door of ["/items", "/search"]) server.answer("GET", door, refused);
  for (const door of ["/items/bulk-actions", "/transfers"])
    server.answer("POST", door, refused);
  try {
    const cli = c.cli.at(server.url).withEnv({ TZ: zone });
    for (const command of [
      ["items", "list"],
      ["search", tag],
      ["items", "bulk-action", "tags", "--add", "never", "--dry-run"],
      ["items", "export", "--type", "core.note", "--format", "json"],
    ]) {
      const sent = async (
        filter: string[],
      ): Promise<(string | undefined)[]> => {
        const before = server.requests.length;
        await cli.run([...command, ...filter]);
        const requests = server.requests.slice(before);
        expect(requests.length, command.join(" ")).toBeGreaterThan(0);
        return requests.map(
          (request) =>
            request.query.get("time_zone") ??
            /"time_zone":"([^"]*)"/.exec(request.body)?.[1],
        );
      };
      // The witness: the same command sends the zone once its filter needs one.
      expect(await sent(FILTER), command.join(" ")).toContain(zone);
      for (const fixed of [
        [],
        ["--filter", 'properties.when eq "2031-06-15"'],
        ["--filter", 'properties.when eq "today"'],
      ])
        expect(
          new Set(await sent(fixed)),
          `${command.join(" ")} ${fixed[1]}`,
        ).toEqual(new Set([undefined]));
    }
  } finally {
    await server.stop();
  }
});
