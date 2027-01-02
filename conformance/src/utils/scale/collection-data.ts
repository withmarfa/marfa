import { int, rng, sentence } from "./folder-generator.js";

const NOTE_BYTES = 25_000;
const LINKS = 6;

/** A title ends in `c<position>`, which no title of `generator.ts` or `folder-generator.ts` does, so it names one item on the whole server and a link to it resolves. The root is position 0. A rerun's titles carry `r<attempt>`. */
export function collectionTitle(n: number, attempt = 0): string {
  const r = rng(n * 37);
  const mark = attempt === 0 ? "" : ` r${attempt}`;
  return `${sentence(r, int(r, 2, 5)).slice(0, -1)}${mark} c${n}`;
}

/** The positions of the other notes that a note links to. */
export function collectionLinks(n: number, notes: number): number[] {
  const r = rng(n * 43);
  const linked = new Set<number>();
  while (linked.size < LINKS) {
    const other = int(r, 1, notes);
    if (other !== n) linked.add(other);
  }
  return [...linked];
}

export function collectionBody(n: number, notes: number, attempt = 0): string {
  const r = rng(n * 41);
  const lines = [`# ${collectionTitle(n, attempt)}`, ""];
  for (const other of collectionLinks(n, notes)) {
    let paragraph = "";
    while (paragraph.length < NOTE_BYTES / LINKS) {
      paragraph += `${sentence(r, int(r, 6, 16))} `;
    }
    lines.push(`${paragraph}See [[${collectionTitle(other, attempt)}]].`, "");
  }
  return lines.join("\n");
}
