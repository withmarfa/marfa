// Fails when a line a change adds carries a comment of a kind the repository's comment rule bans.
//
//   BASE=<commit> HEAD=<commit> node scripts/check-comments.ts   # the lines added from BASE to HEAD
//   node scripts/check-comments.ts --all                         # every line of the checked files counts as added
//
// Banned: our own issue or pull request numbers, the two upper-case markers for work left undone, the two
// phrases for what the code did before, and a doc paragraph of more than four lines (clap help text, the
// docs of a Rust item that derives `Parser`, `Args`, `Subcommand` or `ValueEnum`, is user-facing and not
// counted, though the other banned kinds still apply to it). A phrase such as
// "no longer" is not banned: it often states current behavior. Only whole-line comments are read (`//`
// in Rust, TypeScript and JavaScript, `/* */` blocks in TypeScript and JavaScript, `#` in shell, YAML and
// TOML); a trailing comment is not. The cases are in `check-comments.test.ts`.
import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const LIMIT = 4;
export const SUFFIX =
  "Put the reason in the pull request or an issue, or delete the comment.";

type Kind = "rust" | "js" | "hash";

export interface Finding {
  line: number;
  message: string;
}

export function kindOf(path: string): Kind | undefined {
  if (path.endsWith(".rs")) return "rust";
  if (/\.(ts|tsx|mts|cts|js|mjs|cjs)$/.test(path)) return "js";
  if (/\.(sh|bash|ya?ml|toml)$/.test(path)) return "hash";
  return undefined;
}

// Files a generator writes, the specification (statements, not code comments), Markdown and agent files.
const NOT_CHECKED: readonly RegExp[] = [
  /^packages\/client\/src\/generated\//,
  /^core\/marfa-cli\/COMMANDS\.md$/,
  /^core\/marfa-rules\/src\/(contract\.rs|builtin_catalog\.json)$/,
  /^openapi\.json$/,
  /^conformance\/spec\//,
  /^(\.claude|\.agents|\.codex)\//,
  /\.md$/,
];

export function isChecked(path: string): boolean {
  return (
    !NOT_CHECKED.some((pattern) => pattern.test(path)) &&
    kindOf(path) !== undefined
  );
}

const ISSUE_NUMBER = /(^|[^A-Za-z0-9_./-])#\d{1,5}([^0-9A-Za-z_]|$)/;
const REPOSITORY_ISSUE = /withmarfa\/[A-Za-z0-9._-]+#\d/;
const ISSUE_LINK = /github\.com\/withmarfa\/[^ ]*\/(issues|pull)\/\d/;
const MARKER = /(^|[^A-Za-z0-9_])(TODO|FIXME)([^A-Za-z0-9_]|$)/;
const HISTORY = /(^|[^a-z])(previously|used to be)([^a-z]|$)/;

function banned(text: string): string | undefined {
  if (
    ISSUE_NUMBER.test(text) ||
    REPOSITORY_ISSUE.test(text) ||
    ISSUE_LINK.test(text)
  )
    return "This comment names one of our issues or pull requests.";
  if (MARKER.test(text)) return "This comment holds a TODO or FIXME.";
  if (HISTORY.test(text.toLowerCase()))
    return "This comment says what the code did before.";
  return undefined;
}

const CLAP_DERIVE =
  /^#\[(?:cfg_attr\(.*?,\s*)?derive\(.*\b(Parser|Args|Subcommand|ValueEnum)\b.*\)\]/;
const ITEM = /^(pub(\([^)]*\))?\s+)?(struct|enum)\s/;

// Code with its character literals and strings removed, so that only real brackets remain.
function literalFree(text: string): string {
  return text
    .replace(/'(?:\\u\{[0-9a-fA-F_]+\}|\\x[0-9a-fA-F]{2}|\\.|[^'\\])'/g, "''")
    .replace(/"(?:[^"\\]|\\.)*"/g, '""');
}

// The code of a line with its trailing comment removed too.
function bare(line: string): string {
  return literalFree(line).replace(/\/\/.*$/, "");
}

// Whether the text is one attribute: its first `[` is closed by its last character and by nothing earlier.
function isOneAttribute(text: string): boolean {
  const code = literalFree(text);
  let depth = 0;
  for (let i = 0; i < code.length; i++) {
    if (code[i] === "[") depth++;
    else if (code[i] === "]" && --depth === 0) return i === code.length - 1;
  }
  return false;
}

// The lines of the doc comments on a Rust item that derives a clap trait, and inside its braces.
function clapDocLines(lines: readonly string[]): Set<number> {
  const marked = new Set<number>();
  const isDoc = (s: string): boolean => /^\/\/\/(?!\/)/.test(s);
  for (let i = 0; i < lines.length; i++) {
    if (!ITEM.test((lines[i] ?? "").trimStart())) continue;
    let derives = false;
    const above: number[] = [];
    for (let j = i - 1; j >= 0; j--) {
      const s = (lines[j] ?? "").trimStart();
      if (isDoc(s)) above.push(j + 1);
      else if (s.startsWith("//")) continue;
      else if (s.startsWith("#[")) derives ||= CLAP_DERIVE.test(s);
      else if (s.endsWith("]")) {
        // The end of an attribute that spans lines: read up to the line that opens it.
        let text = s;
        while (j > 0 && !text.startsWith("#[")) {
          j--;
          text = `${(lines[j] ?? "").trim()} ${text}`;
        }
        if (!text.startsWith("#[") || !isOneAttribute(text)) break;
        derives ||= CLAP_DERIVE.test(text);
      } else break;
    }
    if (!derives) continue;
    for (const n of above) marked.add(n);
    let depth = 0;
    let opened = false;
    for (let k = i; k < lines.length; k++) {
      const s = (lines[k] ?? "").trimStart();
      if (isDoc(s)) {
        marked.add(k + 1);
        continue;
      }
      const code = bare(s);
      for (const c of code) {
        if (c === "{") {
          depth++;
          opened = true;
        } else if (c === "}") depth--;
      }
      if ((opened && depth <= 0) || (!opened && code.includes(";"))) break;
    }
  }
  return marked;
}

export type Added = ReadonlySet<number> | "all";

export function checkFile(path: string, text: string, added: Added): Finding[] {
  const kind = kindOf(path);
  if (kind === undefined) return [];
  const isAdded = (n: number): boolean => added === "all" || added.has(n);
  const findings: Finding[] = [];
  const lines = text.split("\n");
  const clap = kind === "rust" ? clapDocLines(lines) : new Set<number>();

  let length = 0;
  let first = 0;
  let inList = false;
  let fence = false;
  const endParagraph = (): void => {
    if (length > LIMIT && first > 0)
      findings.push({
        line: first,
        message: `This doc paragraph is ${String(length)} lines long, and the most it may be is ${String(LIMIT)}.`,
      });
    length = 0;
    first = 0;
  };
  const endRun = (): void => {
    endParagraph();
    inList = false;
    fence = false;
  };
  // A paragraph is consecutive prose lines: an empty line, a list line, a continuation of a list item
  // and a fence end it, and lines inside a fence do not count.
  const docLine = (n: number, body: string): void => {
    if (clap.has(n)) {
      endParagraph();
      inList = false;
      return;
    }
    const s = body.trimStart();
    if (s === "") {
      endParagraph();
      inList = false;
      return;
    }
    if (s.startsWith("```") || s.startsWith("~~~")) {
      endParagraph();
      inList = false;
      fence = !fence;
      return;
    }
    if (fence) return;
    if (/^#{1,6}\s/.test(s)) {
      endParagraph();
      inList = false;
      return;
    }
    if (/^([-*+]|\d+[.)]|@\w+)(\s|$)/.test(s)) {
      endParagraph();
      inList = true;
      return;
    }
    if (inList && /^\s\s+/.test(body)) return;
    inList = false;
    length++;
    if (first === 0 && isAdded(n)) first = n;
  };

  let block: "none" | "doc" | "plain" = "none";
  for (let index = 0; index < lines.length; index++) {
    const n = index + 1;
    const s = (lines[index] ?? "").trimStart();
    let comment: string | undefined;
    let doc: string | undefined;

    if (block !== "none") {
      const end = s.indexOf("*/");
      const inside = end >= 0 ? s.slice(0, end) : s;
      comment = inside.replace(/^\*+/, "");
      if (block === "doc") doc = comment;
      if (end >= 0) block = "none";
    } else if (kind === "js" && s.startsWith("/*")) {
      const end = s.indexOf("*/", 2);
      if (end < 0 || s.slice(end + 2).trim() === "") {
        const isDoc = s.startsWith("/**") && !s.startsWith("/**/");
        const open = isDoc ? 3 : 2;
        comment = end < 0 ? s.slice(open) : s.slice(open, Math.max(end, open));
        if (isDoc) doc = comment;
        if (end < 0) block = isDoc ? "doc" : "plain";
        else if (isDoc) {
          docLine(n, comment);
          endRun();
          doc = undefined;
        }
      }
    } else if (kind !== "hash" && s.startsWith("//")) {
      comment = s.replace(/^\/+/, "").replace(/^!/, "");
      if (kind === "rust" && (/^\/\/\/(?!\/)/.test(s) || s.startsWith("//!")))
        doc = s.slice(3);
    } else if (
      kind === "hash" &&
      s.startsWith("#") &&
      !(n === 1 && s.startsWith("#!"))
    ) {
      comment = s.replace(/^#+/, "");
    }

    if (comment === undefined) {
      endRun();
      continue;
    }
    if (isAdded(n)) {
      const message = banned(comment);
      if (message !== undefined) findings.push({ line: n, message });
    }
    if (doc !== undefined) docLine(n, doc);
    else endRun();
    if (kind === "js" && block === "none") endRun();
  }
  endRun();
  return findings.sort((a, b) => a.line - b.line);
}

// Maps each path to the lines the diff adds. A hunk header gives the count of lines in the hunk, so a
// line of the hunk that looks like a file header is never read as one.
export function addedLines(diff: string): Map<string, Set<number>> {
  const result = new Map<string, Set<number>>();
  let current: Set<number> | undefined;
  let remaining = 0;
  let next = 0;
  let oldRemaining = 0;
  for (const line of diff.split("\n")) {
    if (remaining > 0 || oldRemaining > 0) {
      if (line.startsWith("+")) {
        remaining--;
        current?.add(next);
        next++;
      } else if (line.startsWith("-")) oldRemaining--;
      continue;
    }
    if (line.startsWith("+++ ")) {
      const name = line.slice(4).replace(/\t.*$/, "");
      if (name === "/dev/null") current = undefined;
      else {
        const path = name.replace(/^b\//, "");
        current = result.get(path) ?? new Set<number>();
        result.set(path, current);
      }
      continue;
    }
    const hunk = /^@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
    if (hunk) {
      oldRemaining = hunk[1] === undefined ? 1 : Number(hunk[1]);
      remaining = hunk[3] === undefined ? 1 : Number(hunk[3]);
      next = Number(hunk[2]);
    }
  }
  return result;
}

function git(args: string[]): string {
  return execFileSync("git", ["-c", "core.quotePath=false", ...args], {
    encoding: "utf8",
    maxBuffer: 1 << 30,
    stdio: ["ignore", "pipe", "pipe"],
  });
}

// Reads many files at one commit through one process, in the order of `paths`.
function readAll(head: string, paths: readonly string[]): string[] {
  const result = spawnSync("git", ["cat-file", "--batch"], {
    input: paths.map((path) => `${head}:${path}\n`).join(""),
    maxBuffer: 1 << 30,
  });
  if (result.status !== 0) throw new Error("git cat-file failed");
  const out = result.stdout;
  const texts: string[] = [];
  let at = 0;
  for (const path of paths) {
    const end = out.indexOf(10, at);
    const header = out.toString("utf8", at, end).split(" ");
    if (header[1] !== "blob")
      throw new Error(`${path} is not a file at ${head}`);
    const size = Number(header[2]);
    texts.push(out.toString("utf8", end + 1, end + 1 + size));
    at = end + 1 + size + 1;
  }
  return texts;
}

function tryGit(args: string[]): string | undefined {
  try {
    return git(args);
  } catch {
    return undefined;
  }
}

function annotate(path: string, finding: Finding): string {
  return `::error file=${path},line=${String(finding.line)}::${finding.message} ${SUFFIX}`;
}

function hasCommit(commit: string): boolean {
  return tryGit(["cat-file", "-e", `${commit}^{commit}`]) !== undefined;
}

// Prints each finding and returns whether there was one.
function report(
  head: string,
  files: readonly (readonly [string, Added])[],
): boolean {
  const texts = readAll(
    head,
    files.map(([path]) => path),
  );
  let found = false;
  files.forEach(([path, added], index) => {
    for (const finding of checkFile(path, texts[index] ?? "", added)) {
      console.log(annotate(path, finding));
      found = true;
    }
  });
  return found;
}

export function run(env: NodeJS.ProcessEnv, argv: readonly string[]): number {
  const head = env.HEAD ?? "HEAD";

  if (argv.includes("--all")) {
    const paths = git(["ls-tree", "-r", "--name-only", head])
      .split("\n")
      .filter(isChecked);
    return report(
      head,
      paths.map((path) => [path, "all"] as const),
    )
      ? 1
      : 0;
  }

  const base = env.BASE ?? "";
  if (base === "" || /^0+$/.test(base)) {
    console.log(
      "check-comments: no base commit, so no added line was checked.",
    );
    return 0;
  }
  for (let attempt = 0; attempt < 2 && !hasCommit(base); attempt++) {
    tryGit(["fetch", "--quiet", "--no-tags", "--depth=1", "origin", base]);
  }
  if (!hasCommit(base)) {
    if (env.GITHUB_EVENT_NAME === "push") {
      console.log(
        `::warning::check-comments: the base commit ${base} of this push is gone, as after a forced push, so no added line was checked.`,
      );
      return 0;
    }
    console.error(
      `check-comments: the base commit ${base} is not available, so no added line was checked.`,
    );
    return 2;
  }
  const diff =
    tryGit(["diff", "-U0", "--no-color", `${base}...${head}`, "--"]) ??
    tryGit(["diff", "-U0", "--no-color", base, head, "--"]);
  if (diff === undefined) {
    console.error(
      `check-comments: cannot read the diff from ${base} to ${head}, so no added line was checked.`,
    );
    return 2;
  }
  const files = [...addedLines(diff)].filter(
    ([path, lines]) => lines.size > 0 && isChecked(path),
  );
  return report(head, files) ? 1 : 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exitCode = run(process.env, process.argv.slice(2));
}
