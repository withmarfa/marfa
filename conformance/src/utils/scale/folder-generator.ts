/** A title ends in `f<position>`, so no note's title is another's, and none is the title of an item `generator.ts` seeds, which would make a link ambiguous. A rerun's titles carry `r<attempt>` before it, so its notes never share a title with an earlier attempt's notes, which stay on the server; the first attempt's titles carry no mark. */

const WORDS = (
  "marfa note idea plan draft review sync folder device server rust swift " +
  "connector budget memory speed light reliable design decision ticket epic " +
  "garden kitchen travel book film music photo walk river city friend family " +
  "meeting call email invoice tax health run sleep coffee tea letter project"
).split(" ");

const AREAS = [
  "Work",
  "Home",
  "Reading",
  "Travel",
  "Health",
  "Money",
  "Projects",
  "Journal",
] as const;

export function rng(seed: number): () => number {
  let s = seed | 0;
  return () => {
    s = (s + 0x6d2b79f5) | 0;
    let t = Math.imul(s ^ (s >>> 15), 1 | s);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export const int = (r: () => number, low: number, high: number) =>
  low + Math.floor(r() * (high - low + 1));

export function sentence(r: () => number, words: number): string {
  const text = Array.from(
    { length: words },
    () => WORDS[Math.floor(r() * WORDS.length)],
  ).join(" ");
  return `${text.charAt(0).toUpperCase()}${text.slice(1)}.`;
}

export function folderNoteTitle(n: number, attempt = 0): string {
  const r = rng(n * 31);
  const mark = attempt === 0 ? "" : ` r${attempt}`;
  return `${sentence(r, int(r, 2, 5)).slice(0, -1)}${mark} f${n}`;
}

export interface FolderNote {
  path: string;
  text: string;
}

export function folderNote(n: number, attempt = 0): FolderNote {
  const r = rng(n);
  const area = AREAS[n % AREAS.length];
  const topic = `Topic ${String(n % 40).padStart(2, "0")}`;
  const title = folderNoteTitle(n, attempt);
  const lines = [`# ${title}`, ""];
  for (let p = int(r, 1, 6); p > 0; p--) {
    let paragraph = Array.from({ length: int(r, 1, 4) }, () =>
      sentence(r, int(r, 6, 16)),
    ).join(" ");
    if (r() < 0.4 && n > 1) {
      paragraph += ` See [[${folderNoteTitle(int(r, 1, n - 1), attempt)}]].`;
    }
    lines.push(paragraph, "");
  }
  if (r() < 0.25) {
    lines.push(`- [ ] ${sentence(r, 5)}`, `- [x] ${sentence(r, 4)}`, "");
  }
  return {
    path: `${area}/${topic}/${title}.md`,
    text: lines.join("\n"),
  };
}

export interface FolderAttachment {
  path: string;
  bytes: Buffer;
}

/** Bytes no other attachment has, a rerun's included, so each is uploaded. */
export function folderAttachment(n: number, attempt = 0): FolderAttachment {
  const r = rng(n * 17 + attempt);
  const name = `attachment r${attempt} f${n}.bin`;
  const bytes = Buffer.alloc(int(r, 1_024, 16_384));
  for (let at = 0; at < bytes.length; at++) bytes[at] = int(r, 0, 255);
  bytes.write(name);
  return { path: `Attachments/${name}`, bytes };
}
