import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");
const SCRIPT = join(ROOT, "scripts/check-comments.ts");
const ZEROS = "0".repeat(40);

let repo = "";

function git(...args: string[]): string {
  return execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
}

// Fixtures are lists of lines, so that no line of this file is itself a comment.
function put(path: string, lines: readonly string[]): void {
  const full = join(repo, path);
  mkdirSync(dirname(full), { recursive: true });
  writeFileSync(full, `${lines.join("\n")}\n`);
}

function commit(message: string): void {
  git("add", "-A");
  git("commit", "-q", "-m", message);
}

function check(env: Record<string, string | undefined>, ...argv: string[]) {
  const result = spawnSync("node", [SCRIPT, ...argv], {
    cwd: repo,
    encoding: "utf8",
    env: {
      ...process.env,
      BASE: undefined,
      HEAD: undefined,
      GITHUB_EVENT_NAME: undefined,
      ...env,
    },
  });
  return { status: result.status, out: result.stdout + result.stderr };
}

function findings(out: string): string[] {
  return [...out.matchAll(/^::error file=([^,]*),line=(\d+)::/gm)].map(
    (m) => `${m[1] ?? ""}:${m[2] ?? ""}`,
  );
}

// "pass", or the path:line pairs the check names for the lines the last commit added.
function verdict(): string {
  const { status, out } = check({
    BASE: git("rev-parse", "HEAD~1"),
    HEAD: git("rev-parse", "HEAD"),
  });
  return status === 0 ? "pass" : findings(out).join(" ");
}

// A base commit with one line, then a commit with the content.
function change(
  path: string,
  content: readonly string[],
  base = "let base = 1;",
) {
  put(path, [base]);
  commit("base");
  put(path, content);
  commit("change");
  return verdict();
}

const SLASH = "//";
const DOC = "///";
const HASH = "#";

beforeAll(() => {
  repo = mkdtempSync(join(tmpdir(), "check-comments-"));
  git("init", "-q");
  git("config", "user.email", "test@example.invalid");
  git("config", "user.name", "test");
});

afterAll(() => {
  rmSync(repo, { recursive: true, force: true });
});

describe("a banned kind of comment on an added line fails", () => {
  it.each<[string, string, string[], string]>([
    [
      "an issue number in a Rust comment",
      "a.rs",
      ["let base = 1;", `${SLASH} see #123`],
      "a.rs:2",
    ],
    [
      "an issue number in a doc comment",
      "a.rs",
      [`${DOC} Fixed by #45.`, "let base = 1;"],
      "a.rs:1",
    ],
    [
      "an issue number in a TypeScript comment",
      "a.ts",
      [`${SLASH} see #1234`, "let base = 1;"],
      "a.ts:1",
    ],
    [
      "a repository issue reference",
      "a.rs",
      [`${SLASH} withmarfa/marfa#2526`, "let base = 1;"],
      "a.rs:1",
    ],
    [
      "an issue link",
      "a.rs",
      [
        `${SLASH} https://github.com/withmarfa/marfa/issues/12`,
        "let base = 1;",
      ],
      "a.rs:1",
    ],
    [
      "a pull request link",
      "a.ts",
      [
        `${SLASH} https://github.com/withmarfa/marfa-swift/pull/12`,
        "let base = 1;",
      ],
      "a.ts:1",
    ],
    ["TODO", "a.rs", [`${SLASH} TODO later`, "let base = 1;"], "a.rs:1"],
    ["FIXME", "a.ts", ["let base = 1;", `${SLASH} FIXME`], "a.ts:2"],
    [
      "previously",
      "a.rs",
      [`${SLASH} This was previously a cache.`, "let base = 1;"],
      "a.rs:1",
    ],
    [
      "used to be",
      "a.rs",
      [`${DOC} It used to be public.`, "let base = 1;"],
      "a.rs:1",
    ],
    [
      "a hash number in a shell comment",
      "a.sh",
      [`${HASH} fixes #7`, "let base = 1"],
      "a.sh:1",
    ],
    ["TODO in YAML", "a.yml", ["name: x", `${HASH} TODO later`], "a.yml:2"],
    [
      "FIXME in TOML",
      "a.toml",
      ["name = 1", `${HASH} FIXME later`],
      "a.toml:2",
    ],
    [
      "an issue number in a block comment",
      "a.ts",
      ["/* see #12 */", "let base = 1;"],
      "a.ts:1",
    ],
    [
      "TODO on a line of a doc block",
      "a.ts",
      ["/**", " * Does a thing.", " * TODO later.", " */", "let base = 1;"],
      "a.ts:3",
    ],
    [
      "a banned comment after a block comment",
      "a.ts",
      ["/**", " * Fine.", " */", "let base = 1;", `${SLASH} TODO later`],
      "a.ts:5",
    ],
  ])("%s", (_name, path, content, expected) => {
    expect(change(path, content)).toBe(expected);
  });
});

describe("what the rule keeps passes", () => {
  it.each<[string, string, string[]]>([
    [
      "an issue of another organization",
      "a.rs",
      [
        `${SLASH} apple/swift#12 and https://github.com/rust-lang/rust/issues/123`,
        "let base = 1;",
      ],
    ],
    [
      "an issue tracker link of another organization",
      "a.ts",
      [
        `${SLASH} https://github.com/microsoft/TypeScript/issues/5678`,
        "let base = 1;",
      ],
    ],
    [
      "a word that holds todo in lower case",
      "a.rs",
      [`${SLASH} a todolist`, "let base = 1;"],
    ],
    [
      "no longer",
      "a.rs",
      [`${DOC} A credential the keychain no longer holds.`, "let base = 1;"],
    ],
    [
      "used to without be",
      "a.rs",
      [`${SLASH} Used to sort the rows.`, "let base = 1;"],
    ],
    [
      "a safety comment",
      "a.rs",
      [`${SLASH} SAFETY: the pointer outlives the call.`, "let base = 1;"],
    ],
    [
      "a lint suppression with its reason",
      "a.rs",
      [
        '#[allow(clippy::expect_used, reason = "a constant that cannot fail")]',
        "let base = 1;",
      ],
    ],
    [
      "a Rust attribute",
      "a.rs",
      ["#[derive(Debug)]", "#![forbid(unsafe_code)]", "let base = 1;"],
    ],
    [
      "a directive with its reason",
      "a.ts",
      [
        `${SLASH} eslint-disable-next-line no-console -- the script prints`,
        "let base = 1;",
      ],
    ],
    [
      "a contract statement ID",
      "a.ts",
      [
        `${SLASH} items/version-check, plugins/sign-in-only-request`,
        "let base = 1;",
      ],
    ],
    [
      "a witness marker",
      "a.ts",
      [
        `${SLASH} witness: the same path with the filter removed lists it.`,
        "let base = 1;",
      ],
    ],
    [
      "a CSS colour in a string",
      "a.ts",
      ['const c = "#123";', 'const d = "#abcdef";', "let base = 1;"],
    ],
    ["a shebang", "a.sh", ["#!/usr/bin/env bash", "echo hi"]],
    ["shell expansions", "a.sh", ['echo "${#x[@]}" ${#y} $#', "x=${z#TODO}"]],
    [
      "a trailing banned comment, an accepted gap",
      "a.ts",
      [`let a = 2; ${SLASH} TODO later`, "let base = 1;"],
    ],
    [
      "a banned word in a string",
      "a.ts",
      ['const a = "see #123 and TODO previously";', "let base = 1;"],
    ],
    [
      "a code line after a block comment on the same line",
      "a.ts",
      ["/* TODO */ let a = 1;", "let base = 1;"],
    ],
    [
      "an issue number in a hash comment of Rust",
      "a.rs",
      ['let a = "#123";', "let base = 1;"],
    ],
  ])("%s", (_name, path, content) => {
    expect(change(path, content)).toBe("pass");
  });
});

describe("a doc paragraph of more than four lines fails", () => {
  const rust = (lines: readonly string[], marker = DOC): string[] => [
    ...lines.map((line) => `${marker} ${line}`),
    "let base = 1;",
  ];
  const tsdoc = (lines: readonly string[]): string[] => [
    "/**",
    ...lines.map((line) => ` * ${line}`),
    " */",
    "let base = 1;",
  ];

  it("fails a five-line Rust paragraph at its first line", () => {
    expect(
      change("a.rs", rust(["One.", "Two.", "Three.", "Four.", "Five."])),
    ).toBe("a.rs:1");
  });
  it("fails a five-line inner doc paragraph", () => {
    expect(
      change(
        "a.rs",
        rust(["One.", "Two.", "Three.", "Four.", "Five."], `${SLASH}!`),
      ),
    ).toBe("a.rs:1");
  });
  it("fails a five-line TypeScript paragraph at its first prose line", () => {
    expect(
      change("a.ts", tsdoc(["One.", "Two.", "Three.", "Four.", "Five."])),
    ).toBe("a.ts:2");
  });
  it("fails a five-line paragraph that opens on the line of the block", () => {
    expect(
      change("a.ts", [
        "/** One.",
        " * Two.",
        " * Three.",
        " * Four.",
        " * Five.",
        " */",
        "let base = 1;",
      ]),
    ).toBe("a.ts:1");
  });
  it("passes four lines", () => {
    expect(change("a.rs", rust(["One.", "Two.", "Three.", "Four."]))).toBe(
      "pass",
    );
    expect(change("a.ts", tsdoc(["One.", "Two.", "Three.", "Four."]))).toBe(
      "pass",
    );
  });
  it("passes two short paragraphs split by an empty line", () => {
    expect(
      change(
        "a.rs",
        rust(["One.", "Two.", "Three.", "", "Four.", "Five.", "Six."]).map(
          (l) => l.trimEnd(),
        ),
      ),
    ).toBe("pass");
    expect(
      change(
        "a.ts",
        tsdoc(["One.", "Two.", "Three.", "", "Four.", "Five.", "Six."]).map(
          (l) => l.trimEnd(),
        ),
      ),
    ).toBe("pass");
  });
  it("passes a long list and its continuations", () => {
    const items = [
      "Does a thing.",
      "",
      "- One, which is long",
      "  and continues here.",
      "- Two.",
      "- Three.",
      "- Four.",
      "1. Five.",
      "2. Six.",
    ];
    expect(
      change(
        "a.rs",
        rust(items).map((l) => l.trimEnd()),
      ),
    ).toBe("pass");
    expect(
      change(
        "a.ts",
        tsdoc(items).map((l) => l.trimEnd()),
      ),
    ).toBe("pass");
  });
  it("passes a long tag list in TypeScript", () => {
    expect(
      change(
        "a.ts",
        tsdoc([
          "Does a thing.",
          "",
          "@param a The first,",
          "  which is long.",
          "@param b The second.",
          "@param c The third.",
          "@param d The fourth.",
          "@returns Five.",
        ]),
      ),
    ).toBe("pass");
  });
  it("passes a heading and four lines under it, and a tilde fence", () => {
    expect(
      change("a.rs", rust(["# Errors", "One.", "Two.", "Three.", "Four."])),
    ).toBe("pass");
    expect(change("a.rs", rust(["~~~", "a", "b", "c", "d", "e", "~~~"]))).toBe(
      "pass",
    );
  });
  it("passes a fenced block of six lines", () => {
    const fenced = [
      "Example:",
      "```rust",
      "let a = 1;",
      "let b = 2;",
      "let c = 3;",
      "let d = 4;",
      "let e = 5;",
      "let f = 6;",
      "```",
    ];
    expect(change("a.rs", rust(fenced))).toBe("pass");
    expect(change("a.ts", tsdoc(fenced))).toBe("pass");
  });
  it("passes five plain comment lines, which are not doc", () => {
    expect(
      change("a.rs", rust(["One.", "Two.", "Three.", "Four.", "Five."], SLASH)),
    ).toBe("pass");
    expect(
      change("a.ts", [
        "/*",
        " * One.",
        " * Two.",
        " * Three.",
        " * Four.",
        " * Five.",
        " */",
        "let base = 1;",
      ]),
    ).toBe("pass");
  });
  it("fails when one added line makes a four-line paragraph five", () => {
    put("a.rs", rust(["One.", "Two.", "Three.", "Four."]));
    commit("paragraph");
    put("a.rs", rust(["One.", "Two.", "Three.", "Four.", "Five."]));
    commit("extend");
    expect(verdict()).toBe("a.rs:5");
  });
  it("passes a long paragraph on an unchanged line", () => {
    put("a.rs", [
      ...rust(["One.", "Two.", "Three.", "Four.", "Five."]).slice(0, -1),
      "let base = 3;",
    ]);
    commit("short");
    put("a.rs", rust(["One.", "Two.", "Three.", "Four.", "Five."]));
    commit("long");
    put(
      "a.rs",
      rust(["One.", "Two.", "Three.", "Four.", "Five."])
        .slice(0, -1)
        .concat("let base = 2;"),
    );
    commit("unrelated");
    expect(verdict()).toBe("pass");
  });
});

describe("clap help text is not a comment", () => {
  const five = (indent = ""): string[] =>
    ["One.", "Two.", "Three.", "Four.", "Five."].map(
      (line) => `${indent}${DOC} ${line}`,
    );

  it("passes five lines on a Parser struct, an Args field and a Subcommand variant", () => {
    expect(
      change("a.rs", [
        ...five(),
        "#[derive(Parser)]",
        "pub struct Cli {",
        "    value: u8,",
        "}",
        "#[derive(Args)]",
        "pub struct Add {",
        ...five("    "),
        "    name: String,",
        "}",
        "#[derive(Subcommand)]",
        "pub enum Command {",
        ...five("    "),
        "    Add(Add),",
        "}",
      ]),
    ).toBe("pass");
  });
  it("passes five lines on a ValueEnum and above the attributes", () => {
    expect(
      change("a.rs", [
        ...five(),
        "#[command(about)]",
        "#[derive(Clone, ValueEnum)]",
        "pub enum Mode {",
        '    Plain, // a "{" in a comment',
        '    Fancy(&\'static str), // "}"',
        "}",
      ]),
    ).toBe("pass");
  });
  it("recognises a derive with other traits and a path", () => {
    expect(
      change("a.rs", [
        ...five(),
        "#[derive(Debug, Args)]",
        "pub struct A {}",
        ...five(),
        "#[derive(clap::Parser)]",
        "pub struct B;",
      ]),
    ).toBe("pass");
  });
  it("reads a derive that spans lines, and a command attribute under it", () => {
    expect(
      change("a.rs", [
        ...five(),
        "#[derive(",
        "    Debug,",
        "    Parser,",
        ")]",
        "#[command(",
        '    about = "x",',
        ")]",
        "pub struct Cli {",
        "    value: u8,",
        "}",
      ]),
    ).toBe("pass");
  });
  it("still fails five lines on a plain struct beside them", () => {
    expect(
      change("a.rs", [
        "#[derive(Parser)]",
        "pub struct Cli {",
        ...five("    "),
        "    value: u8,",
        "}",
        ...five(),
        "#[derive(Debug)]",
        "pub struct Plain {",
        ...five("    "),
        "    value: u8,",
        "}",
      ]),
    ).toBe("a.rs:10 a.rs:17");
  });
  it("stops at the closing brace of the clap item", () => {
    expect(
      change("a.rs", [
        "#[derive(Args)]",
        "pub struct A {",
        "    x: u8,",
        "}",
        ...five(),
        "pub fn after() {}",
      ]),
    ).toBe("a.rs:5");
  });
  it("reads a derive in cfg_attr, and a comment between the attributes and the item", () => {
    expect(
      change("a.rs", [
        ...five(),
        '#[cfg_attr(feature = "cli", derive(Parser))]',
        "pub struct A {}",
        ...five(),
        "#[derive(Args)]",
        "// Not a doc comment.",
        "pub struct B;",
      ]),
    ).toBe("pass");
  });
  it("is not led astray by a brace in a character literal", () => {
    expect(
      change("a.rs", [
        "#[derive(Args)]",
        "pub struct A {",
        "    #[arg(default_value_t = '{')]",
        "    open: char,",
        "    #[arg(default_value_t = '\"')]",
        "    quote: char,",
        "}",
        ...five(),
        "pub struct After {}",
      ]),
    ).toBe("a.rs:8");
  });
  it("does not take a line ending in a bracket for the end of an attribute", () => {
    expect(
      change("a.rs", [
        "#[derive(Parser)]",
        "pub struct Cli {}",
        "// See [the docs]",
        ...five(),
        "pub struct Plain {}",
        "#![allow(unused)]",
        ...five(),
        "pub struct Other {}",
      ]),
    ).toBe("a.rs:4 a.rs:11");
  });
  it("still fails a TODO and an issue number inside a clap item", () => {
    expect(
      change("a.rs", [
        "#[derive(Parser)]",
        "pub struct Cli {",
        `    ${DOC} TODO: more.`,
        "    a: u8,",
        `    ${DOC} See #123.`,
        "    b: u8,",
        "}",
      ]),
    ).toBe("a.rs:3 a.rs:5");
  });
});

describe("what a change did not add is not read", () => {
  it("passes the same banned text on an unchanged line", () => {
    put("a.rs", [
      `${SLASH} TODO later, see #12, previously used to be`,
      "let base = 1;",
    ]);
    commit("old");
    put("a.rs", [
      `${SLASH} TODO later, see #12, previously used to be`,
      "let base = 2;",
    ]);
    commit("unrelated");
    expect(verdict()).toBe("pass");
  });

  it.each([
    "packages/client/src/generated/schema.ts",
    "core/marfa-rules/src/contract.rs",
    "core/marfa-cli/COMMANDS.md",
    "conformance/spec/items.md",
    "README.md",
    ".claude/notes.sh",
    ".agents/skills/x/run.sh",
    ".codex/rules.sh",
  ])("passes the excluded path %s", (path) => {
    expect(
      change(path, [
        `${SLASH} TODO #12 previously`,
        `${HASH} TODO #12 previously`,
        "let base = 1;",
      ]),
    ).toBe("pass");
  });

  it("passes a moved file", () => {
    put("old.rs", [`${SLASH} TODO #12`, "let base = 1;"]);
    commit("before move");
    git("mv", "old.rs", "new.rs");
    commit("move");
    expect(verdict()).toBe("pass");
  });

  it("passes a file of another kind", () => {
    put("data.json", ['{"a": "// TODO #1"}']);
    commit("json");
    expect(verdict()).toBe("pass");
  });
});

describe("the run", () => {
  it("fails a diff it cannot read and says so", () => {
    const base = git("rev-parse", "HEAD~1");
    const missing = "0123456789abcdef0123456789abcdef01234567";
    const { status, out } = check({ BASE: base, HEAD: missing });
    expect(status).toBe(2);
    expect(out).toContain(
      `check-comments: cannot read the diff from ${base} to ${missing}, so no added line was checked.`,
    );
  });

  it("fails a base commit it cannot find and says so", () => {
    const missing = "0123456789abcdef0123456789abcdef01234567";
    const { status, out } = check({
      BASE: missing,
      HEAD: git("rev-parse", "HEAD"),
    });
    expect(status).toBe(2);
    expect(out).toContain(`the base commit ${missing} is not available`);
  });

  it("passes a push whose base commit is gone, with a warning, and fails a pull request in that state", () => {
    const missing = "0123456789abcdef0123456789abcdef01234567";
    const head = git("rev-parse", "HEAD");
    const push = check({
      BASE: missing,
      HEAD: head,
      GITHUB_EVENT_NAME: "push",
    });
    expect(push.status).toBe(0);
    expect(push.out).toContain(
      `::warning::check-comments: the base commit ${missing}`,
    );
    expect(
      check({ BASE: missing, HEAD: head, GITHUB_EVENT_NAME: "pull_request" })
        .status,
    ).toBe(2);
  });

  it("still fails a push whose diff it cannot read", () => {
    const { status } = check({
      BASE: git("rev-parse", "HEAD~1"),
      HEAD: "0123456789abcdef0123456789abcdef01234567",
      GITHUB_EVENT_NAME: "push",
    });
    expect(status).toBe(2);
  });

  it("checks nothing for a base of zeros or no base, and says so", () => {
    const none =
      "check-comments: no base commit, so no added line was checked.";
    expect(
      check({ BASE: ZEROS, HEAD: git("rev-parse", "HEAD") }).out.trim(),
    ).toBe(none);
    expect(check({ HEAD: git("rev-parse", "HEAD") }).out.trim()).toBe(none);
  });

  it("names the file, the line, the reason and the fix", () => {
    put("m.rs", ["let a = 1;"]);
    commit("message base");
    put("m.rs", ["let a = 1;", `${SLASH} TODO`]);
    commit("message");
    const { out } = check({
      BASE: git("rev-parse", "HEAD~1"),
      HEAD: git("rev-parse", "HEAD"),
    });
    expect(out.trim()).toBe(
      "::error file=m.rs,line=2::This comment holds a TODO or FIXME. Put the reason in the pull request or an issue, or delete the comment.",
    );
  });

  it("counts every line of the checked files with --all", () => {
    put("old/p.rs", [`${SLASH} TODO older`]);
    commit("older");
    const { status, out } = check({ HEAD: git("rev-parse", "HEAD") }, "--all");
    expect(status).toBe(1);
    expect(findings(out)).toEqual(
      expect.arrayContaining(["m.rs:2", "old/p.rs:1"]),
    );
  });
});
