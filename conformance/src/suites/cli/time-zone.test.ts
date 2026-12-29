import { afterAll, beforeAll, expect, it } from "vitest";
import { dateIn, firstDate } from "../../utils/relative-dates.js";
import { cleanup, trackItem, trackView } from "../../utils/setup.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";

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

it("reads a relative date in the zone each command names", async () => {
  for (const zone of ZONES) {
    const at = ["--time-zone", zone];
    await onToday(zone, "items list", async () => {
      const page = await c.cli.json<{ data: Row[] }>([
        ...["items", "list", "--tag", tag, ...FILTER, ...at],
      ]);
      return page.data.map((row) => row.properties.title);
    });
    await onToday(zone, "search", async () => {
      const page = await c.cli.json<{ data: { item: Row }[] }>([
        ...["search", tag, ...FILTER, ...at],
      ]);
      return page.data.map((hit) => hit.item.properties.title);
    });
    await onToday(zone, "views items", async () => {
      const page = await c.cli.json<{ data: Row[] }>([
        ...["views", "items", view, ...at],
      ]);
      return page.data.map((row) => row.properties.title);
    });
    const groups = await c.cli.json<{ groups: { count: number }[] }>([
      ...["views", "groups", view, ...at],
    ]);
    expect(groups.groups).toMatchObject([{ count: 1 }]);
    await onToday(zone, "items bulk-action", async () => {
      const dry = await c.cli.json<{ ids: string[] }>([
        ...["items", "bulk-action", "tags", "--add", "never", "--dry-run"],
        ...["--tag", tag, ...FILTER, ...at],
      ]);
      const titles: string[] = [];
      for (const id of dry.ids) {
        const read = await c.cli.json<ItemEnvelope>(["items", "get", id]);
        titles.push(String(read.item.properties.title));
      }
      return titles;
    });
  }
});

it("exports what a relative date selects in the zone the command names", async () => {
  for (const zone of ZONES) {
    for (const selection of [
      [
        "--type",
        "core.note",
        "--filter",
        `tags contains "${tag}" AND properties.when eq today`,
      ],
      ["--view", view],
    ]) {
      await onToday(zone, `items export ${selection[0]!}`, async () => {
        const run = await c.cli.run([
          ...["items", "export", ...selection, "--format", "json"],
          ...["--time-zone", zone],
        ]);
        expect(run.code, run.stderr).toBe(0);
        const rows = JSON.parse(run.stdout) as { title: string }[];
        return rows.map((row) => row.title);
      });
    }
  }
});
