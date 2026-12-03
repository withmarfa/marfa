/** A change is found by the marker it carries, never by its position in a list, so changes that arrive out of order, twice or not at all are each judged on their own. */

export interface Written {
  marker: string;
  wroteAt: number;
}

export interface Reading {
  text: string;
  seenAt: number;
}

export interface Matched {
  latenciesMs: number[];
  missing: string[];
}

function escape(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function holdsMarker(text: string, marker: string): boolean {
  return new RegExp(
    `(?<![A-Za-z0-9])${escape(marker)}(?![A-Za-z0-9])`,
    "u",
  ).test(text);
}

export function matchArrivals(
  written: readonly Written[],
  readings: readonly Reading[],
): Matched {
  const latenciesMs: number[] = [];
  const missing: string[] = [];
  for (const change of written) {
    let first: number | null = null;
    for (const reading of readings) {
      // A reading from before the write cannot be this write's arrival.
      if (reading.seenAt < change.wroteAt) continue;
      if (!holdsMarker(reading.text, change.marker)) continue;
      if (first === null || reading.seenAt < first) first = reading.seenAt;
    }
    if (first === null) missing.push(change.marker);
    else latenciesMs.push(first - change.wroteAt);
  }
  return { latenciesMs, missing };
}
