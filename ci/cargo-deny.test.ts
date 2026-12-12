import { execFileSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parse } from "yaml";
import { afterAll, describe, expect, it } from "vitest";

const ROOT = resolve(import.meta.dirname, "..");
const SCRIPT = join(ROOT, "scripts", "cargo-deny.sh");

interface Step {
  name?: string;
  uses?: string;
  if?: string;
  run?: string;
  with?: Record<string, string>;
}
interface Job {
  needs?: string | string[];
  steps?: Step[];
}
interface Workflow {
  on: Record<string, unknown>;
  jobs: Record<string, Job>;
}

const workflow = (file: string): Workflow =>
  parse(
    readFileSync(join(ROOT, ".github", "workflows", file), "utf8"),
  ) as Workflow;

const denyRuns = (job: Job | undefined): string[] =>
  (job?.steps ?? []).flatMap((step) =>
    step.run?.includes("cargo-deny.sh") ? [step.run.trim()] : [],
  );

const installs = (job: Job | undefined): string[] =>
  (job?.steps ?? []).flatMap((step) =>
    step.uses?.startsWith("taiki-e/install-action") && step.with?.tool
      ? [`${step.uses} ${step.with.tool}`]
      : [],
  );

describe("the dependency checks", () => {
  const ci = workflow("ci.yml").jobs["core-deny"];
  const daily = workflow("advisories.yml");
  const release = workflow("release.yml");

  it("checks licenses, bans and sources whenever the CI job runs, and advisories only when the classifier asks", () => {
    expect(denyRuns(ci)).toEqual([
      "scripts/cargo-deny.sh bans licenses sources",
      "scripts/cargo-deny.sh advisories",
    ]);
    const steps = ci?.steps ?? [];
    const licenses = steps.find((s) => s.run?.includes("bans licenses"));
    const advisories = steps.find((s) => s.run?.endsWith("advisories"));
    expect(licenses?.if).toBeUndefined();
    expect(advisories?.if).toBe(
      "${{ !cancelled() && (needs.changes.result != 'success' || needs.changes.outputs.core-advisories != 'false') }}",
    );
  });

  it("checks advisories each day on main, saves no cache, and can be run by hand", () => {
    expect(Object.keys(daily.on).sort()).toEqual([
      "schedule",
      "workflow_dispatch",
    ]);
    const schedule = daily.on.schedule as { cron: string }[];
    expect(schedule).toHaveLength(1);
    expect(schedule[0]?.cron).toMatch(/^([1-9]|[1-5][0-9]) \d+ \* \* \*$/);
    expect(denyRuns(daily.jobs.advisories)).toEqual([
      "scripts/cargo-deny.sh advisories",
    ]);
    const text = readFileSync(
      join(ROOT, ".github", "workflows", "advisories.yml"),
      "utf8",
    );
    expect(text).not.toMatch(/actions\/cache|rust-cache|save-if|pnpm/);
  });

  it("refuses a release with an advisory, before it reads the version", () => {
    expect(denyRuns(release.jobs["require-no-advisories"])).toEqual([
      "scripts/cargo-deny.sh advisories",
    ]);
    expect([release.jobs.version?.needs ?? []].flat()).toContain(
      "require-no-advisories",
    );
  });

  it("installs one cargo-deny release in every job that runs it", () => {
    const all = [
      installs(ci),
      installs(daily.jobs.advisories),
      installs(release.jobs["require-no-advisories"]),
    ];
    expect(all[0]).toHaveLength(1);
    expect(all[0]?.[0]).toMatch(/cargo-deny@0\.20$/);
    expect(all[1]).toEqual(all[0]);
    expect(all[2]).toEqual(all[0]);
  });
});

describe("scripts/cargo-deny.sh", () => {
  const scratch = mkdtempSync(join(tmpdir(), "cargo-deny-"));
  afterAll(() => {
    rmSync(scratch, { recursive: true, force: true });
  });

  function run(name: string, failing: string, ...kinds: string[]) {
    const dir = join(scratch, name);
    mkdirSync(dir, { recursive: true });
    const cargo = join(dir, "cargo");
    writeFileSync(
      cargo,
      [
        "#!/bin/bash",
        'echo "$PWD: $*" >> "$FAKE_DIR/calls"',
        'if [ -n "$FAKE_FAIL" ] && [[ "$*" == *"$FAKE_FAIL"* ]]; then exit 1; fi',
        "",
      ].join("\n"),
    );
    chmodSync(cargo, 0o755);
    let status = 0;
    try {
      execFileSync("bash", [SCRIPT, ...kinds], {
        env: {
          PATH: `${dir}:${process.env.PATH ?? ""}`,
          FAKE_DIR: dir,
          FAKE_FAIL: failing,
        },
        stdio: "pipe",
      });
    } catch (error) {
      status = (error as { status: number }).status;
    }
    const calls = readFileSync(join(dir, "calls"), "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => line.replace(`${ROOT}/`, ""));
    return { status, calls };
  }

  it("runs the kinds it is given for the core workspace and the Swift crate, locked, from core", () => {
    const { status, calls } = run("pass", "", "advisories");
    expect(status).toBe(0);
    expect(calls).toEqual([
      "core: deny --locked check advisories",
      "core: deny --locked --manifest-path bindings/swift/Cargo.toml --config deny.toml check advisories",
    ]);
  });

  it("passes several kinds through as they are", () => {
    const { calls } = run("kinds", "", "bans", "licenses", "sources");
    expect(
      calls.every((call) => call.endsWith("check bans licenses sources")),
    ).toBe(true);
  });

  it.each([
    ["the core workspace", "deny --locked check"],
    ["the Swift crate", "bindings/swift"],
  ])("fails when %s fails, and still checks the other", (_, failing) => {
    const { status, calls } = run(
      `fail-${String(failing.length)}`,
      failing,
      "advisories",
    );
    expect(status).not.toBe(0);
    expect(calls).toHaveLength(2);
  });
});
