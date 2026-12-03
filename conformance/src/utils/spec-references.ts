import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  SPEC_DIR,
  chapterNames,
  isChapterName,
  readChapter,
  withoutDefinitions,
  type Chapter,
} from "./spec-statements.js";

const ID_REFERENCE = /`([a-z][a-z-]*)\/([a-z][a-z0-9]*(?:-[a-z0-9]+)*)`/g;

export interface SpecIndex {
  files: Map<string, string>;
  chapters: Map<string, Chapter>;
  ids: Set<string>;
}

export function indexOf(
  files: Record<string, string>,
  chapterStems?: readonly string[],
): SpecIndex {
  const chapters = new Map<string, Chapter>();
  const ids = new Set<string>();
  for (const [file, text] of Object.entries(files)) {
    const stem = file.replace(/\.md$/, "");
    if (chapterStems !== undefined && !chapterStems.includes(stem)) continue;
    const chapter = readChapter(text);
    chapters.set(stem, chapter);
    for (const statement of chapter.statements) ids.add(statement.id);
  }
  return { files: new Map(Object.entries(files)), chapters, ids };
}

export function readIndex(specDir = SPEC_DIR): SpecIndex {
  const files: Record<string, string> = {};
  for (const name of readdirSync(specDir)) {
    if (name.endsWith(".md")) {
      files[name] = readFileSync(resolve(specDir, name), "utf8");
    }
  }
  const stems = Object.keys(files)
    .map((name) => name.slice(0, -".md".length))
    .filter(isChapterName);
  return indexOf(files, stems);
}

function lineOf(text: string, offset: number): number {
  return text.slice(0, offset).split("\n").length;
}

export interface Checked {
  checked: number;
  problems: string[];
}

export function checkReferences(
  where: string,
  text: string,
  index: SpecIndex,
  options: { definitions: boolean } = { definitions: true },
): Checked {
  const problems: string[] = [];
  let checked = 0;
  const scanned = options.definitions ? text : withoutDefinitions(text);
  for (const found of scanned.matchAll(ID_REFERENCE)) {
    if (!index.chapters.has(found[1])) continue;
    checked += 1;
    const id = `${found[1]}/${found[2]}`;
    if (index.ids.has(id)) continue;
    problems.push(
      `${where} line ${String(lineOf(scanned, found.index))}: \`${id}\` (no such statement)`,
    );
  }
  return { checked, problems };
}

function numberedPatterns(chapters: readonly string[]): RegExp[] {
  const names = chapters.map((name) => name.replace(/-/g, "\\-")).join("|");
  return [
    new RegExp(
      `\\b(?:${names})\\.md\`?(?:'s)?[ \\t]+(?:(?:statement|rule)s?[ \\t]+)?\\d`,
    ),
    new RegExp(`\\(\`?(?:${names})(?:\\.md)?\`?[ \\t]+\\d`),
    /\bstatements?[ \t]+\d/i,
  ];
}

const LINE_MARKER = /^\s*(?:\/\/[/!]?|\/?\*+|#+|--|<!--)?\s*/;

const LIST_ITEM = /^(?:\d+[.)]|[-+])\s/;

export function numberedReferences(
  text: string,
  chapters: readonly string[] = chapterNames(),
): number[] {
  const patterns = numberedPatterns(chapters);
  const refers = (line: string) =>
    patterns.some((pattern) => pattern.test(line));
  const lines = text.split("\n");
  const out: number[] = [];
  lines.forEach((line, index) => {
    const next = lines[index + 1];
    if (refers(line)) {
      out.push(index + 1);
      return;
    }
    if (next === undefined || refers(next)) return;
    const continued = next.replace(LINE_MARKER, "");
    if (LIST_ITEM.test(continued)) return;
    const joined = `${line.trimEnd()} ${continued}`;
    if (refers(joined)) out.push(index + 1);
  });
  return out;
}

export const REPOSITORY_ROOT = resolve(SPEC_DIR, "..", "..");

/** Read from Git, not by walking the tree, so ignored dependencies, build output and other worktrees are never read. */
export function trackedTextFiles(
  root = REPOSITORY_ROOT,
): { path: string; text: string }[] {
  const listed = execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const out: { path: string; text: string }[] = [];
  for (const path of listed.split("\0")) {
    if (path === "") continue;
    let bytes: Buffer;
    try {
      bytes = readFileSync(resolve(root, path));
    } catch {
      continue;
    }
    if (bytes.includes(0)) continue;
    out.push({ path, text: bytes.toString("utf8") });
  }
  return out;
}
