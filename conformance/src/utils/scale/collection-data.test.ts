import { describe, expect, it } from "vitest";
import { collectionBody, collectionTitle } from "./collection-data.js";
import { folderNoteTitle } from "./folder-generator.js";
import { scaleItem } from "./generator.js";

const NOTES = 1_500;

describe("the generated collection", () => {
  it("shares no title within itself, with a rerun or with what the other steps make", () => {
    const titles: string[] = [];
    for (let n = 0; n <= NOTES; n++) {
      titles.push(
        collectionTitle(n),
        collectionTitle(n, 1),
        folderNoteTitle(n + 1),
        folderNoteTitle(n + 1, 1),
        String(scaleItem(n + 1).properties?.title),
      );
    }
    const folded = titles.map((title) => title.toLowerCase());
    expect(new Set(folded).size).toBe(folded.length);
  });

  it.each([0, 1])(
    "links each note of attempt %i to six other notes of the same attempt",
    (attempt) => {
      const titles = new Set<string>();
      for (let n = 1; n <= NOTES; n++) titles.add(collectionTitle(n, attempt));
      for (let n = 1; n <= NOTES; n += 50) {
        const body = collectionBody(n, NOTES, attempt);
        const links = [...body.matchAll(/\[\[([^\]]+)\]\]/g)].map((m) => m[1]);
        expect(new Set(links).size, `note ${n}`).toBe(6);
        expect(links).not.toContain(collectionTitle(n, attempt));
        for (const link of links) expect(titles.has(link ?? "")).toBe(true);
      }
    },
  );

  it("makes each note about 25 KB", () => {
    for (let n = 1; n <= NOTES; n += 50) {
      const bytes = Buffer.byteLength(collectionBody(n, NOTES));
      expect(bytes).toBeGreaterThan(25_000);
      expect(bytes).toBeLessThan(27_000);
    }
  });
});
