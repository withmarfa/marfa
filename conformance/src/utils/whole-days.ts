import { expect } from "vitest";
import type { MarfaClient } from "../client/api.js";

/** Midday in UTC, when it is the same date for every one of `READERS`. */
export const NOW = "2032-07-01T12:00:00.000Z";
export const TODAY = "2032-07-01";
export const READERS = ["UTC", "America/New_York", "Asia/Tokyo"] as const;

interface Dated {
  type: string;
  properties: Record<string, unknown>;
  /** Each value as a reader meets it: a date alone for a whole day, or the instant of a time. */
  means: Record<string, string>;
}

const LONDON = { timezone: "Europe/London" };
/** Midnight in London as 1 July begins, which is still 30 June in UTC. */
const MIDNIGHT = "2032-06-30T23:00:00.000Z";
/** 20:00 on 30 June in New York, at the instant 1 July begins in UTC. */
const MIDNIGHT_UTC_FROM_NEW_YORK = "2032-06-30T20:00:00-04:00";
const DAY_AFTER = "2032-07-02";

const event = (
  properties: Record<string, unknown>,
  means: Record<string, string>,
): Dated => ({ type: "core.event", properties, means });

const task = (
  due_at: string,
  more: Record<string, unknown>,
  means = TODAY,
): Dated => ({
  type: "core.task",
  properties: { due_at, ...more },
  means: { due_at: means },
});

export const DATED: Record<string, Dated> = {
  "an all-day event in London": event(
    {
      starts_at: MIDNIGHT,
      ends_at: "2032-07-01T23:00:00.000Z",
      original_starts_at: "2032-07-01T23:00:00.000Z",
      all_day: true,
      ...LONDON,
    },
    { starts_at: TODAY, ends_at: DAY_AFTER, original_starts_at: DAY_AFTER },
  ),
  "an all-day event 14 hours ahead of UTC": event(
    {
      starts_at: "2032-06-30T10:00:00.000Z",
      all_day: true,
      timezone: "Pacific/Kiritimati",
    },
    { starts_at: TODAY },
  ),
  "an all-day event 11 hours behind UTC": event(
    {
      starts_at: "2032-07-01T11:00:00.000Z",
      all_day: true,
      timezone: "Pacific/Pago_Pago",
    },
    { starts_at: TODAY },
  ),
  "an all-day event late on its day": event(
    { starts_at: "2032-07-01T22:30:00.000Z", all_day: true, ...LONDON },
    { starts_at: TODAY },
  ),
  "an all-day event with no zone": event(
    { starts_at: "2032-07-01T00:00:00.000Z", all_day: true },
    { starts_at: TODAY },
  ),
  "an all-day event at midnight in London with no zone": event(
    { starts_at: MIDNIGHT, all_day: true },
    { starts_at: MIDNIGHT },
  ),
  "an all-day event on a date alone": event(
    { starts_at: TODAY, all_day: true, timezone: "Asia/Tokyo" },
    { starts_at: TODAY },
  ),
  "an all-day event that ends in another zone": event(
    {
      ends_at: "2032-07-01T23:00:00.000Z",
      all_day: true,
      end_timezone: "Asia/Tokyo",
      ...LONDON,
    },
    { ends_at: DAY_AFTER },
  ),
  "an event at midnight in London": event(
    { starts_at: MIDNIGHT, ends_at: MIDNIGHT, all_day: false, ...LONDON },
    { starts_at: MIDNIGHT, ends_at: MIDNIGHT },
  ),
  "an event dated by its year": event(
    { starts_at: MIDNIGHT, precision: "year", ...LONDON },
    { starts_at: TODAY },
  ),
  "a task due on a day": task(MIDNIGHT, { precision: "day", ...LONDON }),
  "a task due in a month": task(MIDNIGHT, { precision: "month", ...LONDON }),
  "a task due on a day in no zone": task("2032-07-01T00:00:00.000Z", {
    precision: "day",
  }),
  "a task due on a day written with no seconds": task(
    "2032-07-01T00:00+00:00",
    { precision: "day" },
  ),
  "a task due at midnight in UTC, written in New York's time": task(
    MIDNIGHT_UTC_FROM_NEW_YORK,
    { precision: "day" },
    MIDNIGHT_UTC_FROM_NEW_YORK,
  ),
  "a task due on a day that starts at a time": {
    type: "core.task",
    properties: {
      starts_at: "2032-07-02T01:00:00.000Z",
      due_at: "2032-07-02T23:00:00.000Z",
      precision: "day",
      ...LONDON,
    },
    means: { starts_at: "2032-07-02T01:00:00.000Z", due_at: "2032-07-03" },
  },
  "an all-day note that starts and is due on a day": {
    type: "core.note",
    properties: {
      body: "A note",
      starts_at: MIDNIGHT,
      due_at: "2032-07-01T23:00:00.000Z",
      all_day: true,
      precision: "day",
      ...LONDON,
    },
    means: { starts_at: TODAY, due_at: DAY_AFTER },
  },
  "a task due at a time": task(
    MIDNIGHT,
    { precision: "time", ...LONDON },
    MIDNIGHT,
  ),
  "a note due at midnight in London in a zone nobody knows": {
    type: "core.note",
    properties: {
      body: "A note",
      due_at: MIDNIGHT,
      precision: "day",
      timezone: "Mars/Olympus",
    },
    means: { due_at: MIDNIGHT },
  },
  "a note due on a day in a zone nobody knows": {
    type: "core.note",
    properties: {
      body: "A note",
      due_at: "2032-07-01T00:00:00.000Z",
      precision: "day",
      timezone: "Mars/Olympus",
    },
    means: { due_at: TODAY },
  },
  "a note that began on a day": {
    type: "core.note",
    properties: {
      body: "A note",
      began_at: MIDNIGHT,
      precision: "day",
      ...LONDON,
    },
    means: { began_at: MIDNIGHT },
  },
};

export const FIELDS = [
  "starts_at",
  "ends_at",
  "original_starts_at",
  "due_at",
  "began_at",
] as const;

/** Writes `DATED` under `tag`, and answers each item's name by its ID. */
export async function writeDated(
  client: MarfaClient,
  tag: string,
): Promise<Map<string, string>> {
  const names = new Map<string, string>();
  for (const [name, { type, properties }] of Object.entries(DATED)) {
    const made = await client.createItem({
      type,
      tags: [tag],
      properties: { title: name, ...properties },
    });
    expect(made.status, `${name}: ${JSON.stringify(made.error)}`).toBe(201);
    names.set(made.data.item.id, name);
  }
  return names;
}
