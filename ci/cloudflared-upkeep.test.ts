import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");
const SCRIPT = join(ROOT, "scripts", "prepare-cloudflared-move.sh");

const PINNED = "2027.1.0";
const NEWEST = "2027.2.0";
const PIN = "scripts/release/cloudflared.txt";
const BUNDLE = "scripts/release/cloudflared-licences.txt";
const BRANCH = `automation/cloudflared-${NEWEST}`;

describe("scripts/prepare-cloudflared-move.sh", () => {
  const scratch = mkdtempSync(join(tmpdir(), "cloudflared-upkeep-"));
  afterAll(() => {
    rmSync(scratch, { recursive: true, force: true });
  });

  // A checkout with a real origin, a stand-in for the updater and one for `gh`.
  function checkout(name: string) {
    const dir = join(scratch, name);
    const repo = join(dir, "repo");
    const origin = join(dir, "origin.git");
    mkdirSync(join(repo, "scripts", "release"), { recursive: true });
    mkdirSync(join(dir, "bin"));
    const program = (path: string, lines: string[]) => {
      writeFileSync(path, ["#!/bin/sh", ...lines, ""].join("\n"));
      chmodSync(path, 0o755);
    };
    program(join(repo, "scripts", "update-cloudflared.sh"), [
      'cd "$(dirname "$0")/release"',
      'echo "version $FAKE_NEWEST" > cloudflared.txt',
      'echo "bundle of $FAKE_NEWEST" > cloudflared-licences.txt',
    ]);
    copyFileSync(
      join(ROOT, "scripts", "release", "cloudflared-pins.sh"),
      join(repo, "scripts", "release", "cloudflared-pins.sh"),
    );
    writeFileSync(join(repo, PIN), `version ${PINNED}\n`);
    writeFileSync(join(repo, BUNDLE), `bundle of ${PINNED}\n`);
    program(join(dir, "bin", "gh"), [
      'echo "$*" >> "$FAKE_DIR/calls"',
      'case "$1 $2" in',
      '  "api repos/cloudflare/cloudflared/releases/latest") cat "$FAKE_DIR/release.json" ;;',
      '  "issue list") printf "%s" "$FAKE_ISSUES" ;;',
      '  "issue create") [ -z "$FAKE_NO_ISSUE" ] ;;',
      '  "issue edit" | "issue comment") ;;',
      "  *) exit 97 ;;",
      "esac",
    ]);
    const env = {
      PATH: `${join(dir, "bin")}:${process.env.PATH ?? ""}`,
      HOME: dir,
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: "/dev/null",
    };
    const git = (...args: string[]) =>
      execFileSync("git", ["-C", repo, ...args], {
        env,
        encoding: "utf8",
      }).trim();
    execFileSync("git", ["init", "--quiet", "--bare", origin], { env });
    git("init", "--quiet", "--initial-branch=main");
    git("add", ".");
    git(
      "-c",
      "user.name=test",
      "-c",
      "user.email=test@example.test",
      "commit",
      "--quiet",
      "-m",
      "base",
    );
    git("remote", "add", "origin", origin);

    const run = (
      setup: {
        newest?: string;
        issues?: unknown;
        noIssue?: boolean;
      } = {},
      ...args: string[]
    ) => {
      const newest = setup.newest ?? NEWEST;
      writeFileSync(
        join(dir, "release.json"),
        JSON.stringify({
          tag_name: newest,
          published_at: "2027-02-01T12:00:00Z",
        }),
      );
      writeFileSync(join(dir, "calls"), "");
      git("switch", "--quiet", "main");
      const ran = spawnSync("bash", [SCRIPT, ...args], {
        cwd: repo,
        encoding: "utf8",
        env: {
          ...env,
          FAKE_DIR: dir,
          FAKE_NEWEST: newest,
          FAKE_ISSUES: JSON.stringify(setup.issues ?? []),
          FAKE_NO_ISSUE: setup.noIssue ? "1" : "",
          GH_TOKEN: "test-token",
          GITHUB_REPOSITORY: "withmarfa/marfa",
        },
      });
      const calls = readFileSync(join(dir, "calls"), "utf8").split("\n");
      return {
        status: ran.status,
        output: ran.stdout + ran.stderr,
        list: calls.find((call) => call.startsWith("issue list")),
        writes: calls.filter((call) =>
          /^issue (create|edit|comment) /.test(call),
        ),
      };
    };
    const pushed = () => git("ls-remote", "origin");
    return { git, run, pushed };
  }

  it("does nothing when the pin is the newest release, and fails when the newest is older", () => {
    const { run, pushed } = checkout("no-move");
    const current = run({ newest: PINNED });
    expect(current.status, current.output).toBe(0);
    expect(current.output).toContain("Nothing to do");
    const withdrawn = run({ newest: "2026.12.9" });
    expect(withdrawn.status).not.toBe(0);
    expect(withdrawn.output).toContain("find out whether Cloudflare withdrew");
    expect([...current.writes, ...withdrawn.writes]).toEqual([]);
    expect(pushed()).toBe("");
  });

  it("pushes the pin and the license bundle on a branch of their own, and opens the issue", () => {
    const { git, run } = checkout("move");
    const result = run();
    expect(result.status, result.output).toBe(0);
    git("fetch", "--quiet", "origin", BRANCH);
    expect(
      git("diff", "--name-only", "main", "FETCH_HEAD").split("\n"),
    ).toEqual([BUNDLE, PIN]);
    expect(git("show", `FETCH_HEAD:${PIN}`)).toBe(`version ${NEWEST}`);
    expect(git("log", "-1", "--format=%an: %s", "FETCH_HEAD")).toBe(
      `github-actions[bot]: build(deps): move cloudflared to ${NEWEST}`,
    );
    expect(result.writes).toHaveLength(1);
    expect(result.writes[0]).toContain(
      `issue create --repo withmarfa/marfa --title Move cloudflared to ${NEWEST} --label ci`,
    );
  });

  it("never rewrites a pushed branch, so the next run only makes or edits the issue", () => {
    const { git, run, pushed } = checkout("rerun");
    expect(run({ noIssue: true }).status).not.toBe(0);
    // A person finishes the move on the branch.
    git("config", "user.name", "person");
    git("config", "user.email", "person@example.test");
    git("commit", "--quiet", "--allow-empty", "-m", "follow the new messages");
    git("push", "--quiet", "origin", `HEAD:refs/heads/${BRANCH}`);
    const first = pushed();
    expect(first).toContain(BRANCH);

    const again = run();
    expect(again.status, again.output).toBe(0);
    expect(again.writes[0]).toMatch(/^issue create /);

    const older = [{ number: 7, title: "Move cloudflared to 2027.1.5" }];
    const edited = run({ issues: older });
    expect(edited.status, edited.output).toBe(0);
    expect(edited.list).toContain("--app github-actions");
    expect(edited.writes).toHaveLength(2);
    expect(edited.writes[1]).toContain(
      `issue edit 7 --repo withmarfa/marfa --title Move cloudflared to ${NEWEST}`,
    );
    expect(edited.writes[0]).toContain(`Cloudflare released ${NEWEST}.`);

    const same = [{ number: 7, title: `Move cloudflared to ${NEWEST}` }];
    expect(run({ issues: same }).writes).toHaveLength(1);
    expect(pushed()).toBe(first);
  });

  it("tries a move from an older pin on a dry run, and changes nothing", () => {
    const { git, run, pushed } = checkout("dry");
    const result = run(
      { newest: PINNED },
      "--dry-run",
      "--pinned",
      "2026.12.0",
    );
    expect(result.status, result.output).toBe(0);
    expect(result.output).toContain(
      `Dry run: would push automation/cloudflared-${PINNED} and open the issue.`,
    );
    expect(result.writes).toEqual([]);
    expect(pushed()).toBe("");
    expect(git("status", "--porcelain")).toBe("");

    const real = run({}, "--pinned", "2026.12.0");
    expect(real.status).not.toBe(0);
    expect(real.output).toContain("only for a dry run");
  });

  it.each(["v2027.2.0", "2027.2.0\n; touch owned"])(
    "refuses a newest release named %j, and writes nothing",
    (newest) => {
      const { run, pushed } = checkout(`untidy-${String(newest.length)}`);
      const result = run({ newest });
      expect(result.status).not.toBe(0);
      expect(result.output).toContain("not YYYY.M.N");
      expect(result.writes).toEqual([]);
      expect(pushed()).toBe("");
    },
  );
});
