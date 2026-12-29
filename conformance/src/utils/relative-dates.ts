import { expect } from "vitest";
import type { MarfaClient } from "../client/api.js";
import type { FreshServer } from "./fresh-server.js";
import { DAY_MS } from "./moved-clock.js";

export interface Moment {
  name: string;
  zone: string;
  now: string;
  /** The date in `zone` at `now`, and the instants it begins at and ends before. */
  today: string;
  begins: string;
  ends: string;
}

/** In order, because a server's clock only moves forward. */
export const MOMENTS: Moment[] = [
  {
    name: "a short day, as clocks go forward",
    zone: "Europe/London",
    now: "2031-03-30T22:30:00.000Z",
    today: "2031-03-30",
    begins: "2031-03-30T00:00:00.000Z",
    ends: "2031-03-30T23:00:00.000Z",
  },
  {
    name: "a day whose midnight the clocks skip",
    zone: "Africa/Cairo",
    now: "2031-04-24T22:30:00.000Z",
    today: "2031-04-25",
    begins: "2031-04-24T22:00:00.000Z",
    ends: "2031-04-25T21:00:00.000Z",
  },
  {
    name: "the first of a month, ahead of UTC by five hours and 45 minutes",
    zone: "Asia/Kathmandu",
    now: "2031-04-30T18:30:00.000Z",
    today: "2031-05-01",
    begins: "2031-04-30T18:15:00.000Z",
    ends: "2031-05-01T18:15:00.000Z",
  },
  {
    name: "an evening behind UTC, whose date is the day before",
    zone: "America/New_York",
    now: "2031-07-05T03:30:00.000Z",
    today: "2031-07-04",
    begins: "2031-07-04T04:00:00.000Z",
    ends: "2031-07-05T04:00:00.000Z",
  },
  {
    name: "a long day, as clocks go back",
    zone: "Europe/London",
    now: "2031-10-26T23:30:00.000Z",
    today: "2031-10-26",
    begins: "2031-10-25T23:00:00.000Z",
    ends: "2031-10-27T00:00:00.000Z",
  },
  {
    name: "the last of a year, in a week that spans two",
    zone: "Europe/London",
    now: "2031-12-31T23:30:00.000Z",
    today: "2031-12-31",
    begins: "2031-12-31T00:00:00.000Z",
    ends: "2032-01-01T00:00:00.000Z",
  },
];

export type Unit = "day" | "week" | "month" | "year";

export const WORDS: Record<Unit, string> = {
  day: "today",
  week: "this_week",
  month: "this_month",
  year: "this_year",
};

export const OPERATORS = ["eq", "neq", "lt", "lte", "gt", "gte", "in"] as const;

const dateText = (at: Date): string => at.toISOString().slice(0, 10);

/** The first date of the unit `away` units on from the one that holds `today`. */
export function firstDate(today: string, unit: Unit, away: number): string {
  const at = new Date(`${today}T00:00:00Z`);
  const [year, month] = [at.getUTCFullYear(), at.getUTCMonth()];
  if (unit === "month") return dateText(new Date(Date.UTC(year, month + away)));
  if (unit === "year") return dateText(new Date(Date.UTC(year + away, 0)));
  const weekday = (at.getUTCDay() + 6) % 7;
  const days = unit === "day" ? away : away * 7 - weekday;
  return dateText(new Date(at.getTime() + days * DAY_MS));
}

/** The date a stored text is on for a reader in `zone`, from the runtime's own time zone data. */
export function dateIn(zone: string, text: unknown): string | undefined {
  if (typeof text !== "string") return undefined;
  if (/^\d{4}-\d\d-\d\d$/.test(text)) return text;
  const at = Date.parse(text);
  if (!text.includes("T") || Number.isNaN(at)) return undefined;
  return new Intl.DateTimeFormat("en-CA", {
    timeZone: zone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).format(at);
}

export interface Relative {
  unit: Unit;
  away: number;
}

export const relativeText = ({ unit, away }: Relative): string =>
  away === 0
    ? WORDS[unit]
    : `${WORDS[unit]}${away > 0 ? "+" : ""}${String(away)}`;

export const conditionOf = (
  field: string,
  operator: (typeof OPERATORS)[number],
  relative: Relative,
): string => {
  const text = relativeText(relative);
  return `${field} ${operator} ${operator === "in" ? `[${text}]` : text}`;
};

/** Whether `<field> <operator> <relative>` selects an item that holds `value`, for a reader in `zone` on `today`. */
export function selects(
  value: unknown,
  operator: (typeof OPERATORS)[number],
  relative: Relative,
  zone: string,
  today: string,
): boolean {
  const from = firstDate(today, relative.unit, relative.away);
  const to = firstDate(today, relative.unit, relative.away + 1);
  const on = (held: unknown): boolean => {
    const date = dateIn(zone, held);
    if (date === undefined) return false;
    if (operator === "lt") return date < from;
    if (operator === "gte") return date >= from;
    if (operator === "lte") return date < to;
    if (operator === "gt") return date >= to;
    return date >= from && date < to;
  };
  const whole = ["eq", "neq", "in"].includes(operator);
  const held = Array.isArray(value) ? whole && value.some(on) : on(value);
  if (operator !== "neq") return held;
  return value !== null && value !== undefined && !held;
}

const shifted = (instant: string, ms: number): string =>
  new Date(Date.parse(instant) + ms).toISOString();

/** An instant written with another offset, to the minute. */
const spelledAt = (instant: string, minutes: number): string => {
  const wall = shifted(instant, minutes * 60_000).slice(0, 16);
  const size = Math.abs(minutes);
  const two = (part: number): string => String(part).padStart(2, "0");
  return `${wall}${minutes < 0 ? "-" : "+"}${two(Math.floor(size / 60))}:${two(size % 60)}`;
};

/** Values at each edge of the moment's day, spelled each way a document writes a time, and values that name no date. */
export function probesOf(moment: Moment): Record<string, unknown> {
  const { today, begins, ends } = moment;
  const date = (away: number): string => firstDate(today, "day", away);
  return {
    "the day before": date(-1),
    "the day": today,
    "the day after": date(1),
    "a week before": date(-7),
    "a month before": firstDate(today, "month", -1),
    "a year after": firstDate(today, "year", 1),
    "just before it begins": shifted(begins, -1),
    "as it begins": begins,
    "just before it ends": shifted(ends, -1),
    "as it ends": ends,
    "as it begins, ahead of UTC": spelledAt(begins, 330),
    "a minute before it begins, behind UTC": spelledAt(
      shifted(begins, -60_000),
      -480,
    ),
    "as it ends, behind UTC": spelledAt(ends, -480),
    "a list with the day": ["2020-01-01", today],
    "a list without it": [date(-1), date(1)],
    "an empty list": [],
    words: "soon",
    "a number": 20_310_330,
    "a boolean": true,
    null: null,
  };
}

/** Pauses the server's clock at `now`. */
export async function standAt(server: FreshServer, now: string): Promise<void> {
  const at = await server.pauseClock(true);
  const left = Date.parse(now) - at;
  expect(left, `the clock is past ${now}`).toBeGreaterThanOrEqual(0);
  if (left > 0) await server.advanceClock(left);
}

export async function seeded(
  client: MarfaClient,
  tag: string,
  values: Record<string, unknown>,
): Promise<Map<string, unknown>> {
  const held = new Map<string, unknown>();
  for (const [name, value] of Object.entries(values)) {
    const made = await client.createItem({
      type: "core.note",
      tags: [tag],
      properties: { title: name, body: tag, when: value },
    });
    expect(made.status, `${name}: ${JSON.stringify(made.error)}`).toBe(201);
    held.set(made.data.item.id, value);
  }
  return held;
}
