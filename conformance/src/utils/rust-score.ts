import { readdirSync } from "node:fs";
import { join } from "node:path";
import { RUN_APART } from "./shard-weights.js";

export const CONTRACT_PROJECTS = [
  "correctness",
  "compliance",
  "sync",
  "device",
  "cli",
] as const;

export type ContractProject = (typeof CONTRACT_PROJECTS)[number];

export interface VitestReport {
  testResults: {
    name: string;
    status: string;
    assertionResults: ReportedTest[];
  }[];
}

/** Vitest's JSON report has no retry count: a test that failed and then passed is `passed`, with the first try's failure still in `failureMessages`. */
export interface ReportedTest {
  status: string;
  fullName?: string;
  failureMessages?: string[];
  meta?: { onlyOn?: unknown; unobservable?: unknown };
}

export interface RetriedTest {
  file: string;
  title: string;
  failure: string;
}

/** `diagnostic().flaky` exists only in the process that ran the test, so the retry is read from `failureMessages` across every job's reports. */
export function retryFailure(test: ReportedTest): string | undefined {
  if (test.status !== "passed") return undefined;
  const first: unknown = test.failureMessages?.[0];
  if (first === undefined) return undefined;
  if (typeof first !== "string") return "no message";
  const line = first.split("\n")[0]?.trim() ?? "";
  return line === "" ? "no message" : line.slice(0, 200);
}

export function excuse(
  test: ReportedTest,
  platform: string,
): string | undefined {
  if (test.status !== "skipped") return undefined;
  const { onlyOn, unobservable } = test.meta ?? {};
  if (typeof onlyOn === "string" && onlyOn !== platform) {
    return `runs only on ${onlyOn}`;
  }
  if (typeof unobservable === "string" && unobservable !== "") {
    return unobservable;
  }
  return undefined;
}

export interface FileScore {
  file: string;
  project: string;
  passed: number;
  total: number;
  excused: string[];
  retried: RetriedTest[];
  reported: boolean;
  broken: boolean;
  judged: boolean;
}

export interface ProjectScore {
  project: string;
  files: number;
  filesPassing: number;
  passed: number;
  total: number;
}

export interface Score {
  files: FileScore[];
  projects: ProjectScore[];
  passed: number;
  total: number;
  filesPassing: number;
  failures: string[];
  retried: RetriedTest[];
  platform: string;
}

export interface ScoreOptions {
  platform: string;
}

export function fixturePath(name: string): string {
  const at = name.lastIndexOf("/src/suites/");
  return at < 0 ? name : name.slice(at + 1);
}

export function contractFiles(root: string): string[] {
  const found: string[] = [];
  const walk = (directory: string): void => {
    for (const entry of readdirSync(join(root, directory), {
      withFileTypes: true,
    })) {
      const path = `${directory}/${entry.name}`;
      if (entry.isDirectory()) walk(path);
      else if (
        entry.name.endsWith(".test.ts") &&
        !entry.name.endsWith(".decision.test.ts")
      ) {
        found.push(path);
      }
    }
  };
  for (const project of CONTRACT_PROJECTS) walk(`src/suites/${project}`);
  return found.sort();
}

export function inProjects(
  file: string,
  projects: readonly ContractProject[],
): boolean {
  return projects.some((project) => file.startsWith(`src/suites/${project}/`));
}

/** A report of another project's file is a shard that ran and would go unjudged, so the reports must name nothing else. */
export function scopeToProjects(
  reports: readonly VitestReport[],
  files: readonly string[],
  projects: readonly ContractProject[],
  runApart = true,
): string[] {
  const stray = reports
    .flatMap((report) =>
      report.testResults.map((result) => fixturePath(result.name)),
    )
    .filter(
      (file) =>
        inProjects(file, CONTRACT_PROJECTS) && !inProjects(file, projects),
    )
    .sort();
  if (stray.length > 0) {
    throw new Error(
      `--projects names ${projects.join(",")}, but the reports name files of other projects, which would go unjudged: ${stray.slice(0, 5).join(", ")}`,
    );
  }
  return files.filter(
    (file) =>
      inProjects(file, projects) && (runApart || !RUN_APART.includes(file)),
  );
}

const projectOf = (file: string): string => file.split("/")[2] ?? "";

const whole = (file: FileScore): boolean =>
  file.reported &&
  !file.broken &&
  (file.total > 0 || file.excused.length > 0) &&
  file.passed === file.total;

export function scoreRun(
  reports: readonly VitestReport[],
  files: readonly string[],
  { platform }: ScoreOptions,
): Score {
  const byFile = new Map<string, FileScore>();
  const judgedSet = new Set(files);
  const blank = (file: string): FileScore => ({
    file,
    project: projectOf(file),
    passed: 0,
    total: 0,
    reported: false,
    broken: false,
    excused: [],
    retried: [],
    judged: judgedSet.has(file),
  });
  for (const file of files) byFile.set(file, blank(file));
  for (const report of reports) {
    for (const result of report.testResults) {
      const file = fixturePath(result.name);
      if (!inProjects(file, CONTRACT_PROJECTS)) continue;
      const score = byFile.get(file) ?? blank(file);
      if (score.reported) {
        throw new Error(`two reports name ${file}`);
      }
      score.reported = true;
      score.excused = result.assertionResults.flatMap((test) => {
        const why = excuse(test, platform);
        return why === undefined
          ? []
          : [`${test.fullName ?? "a test"}: ${why}`];
      });
      score.retried = result.assertionResults.flatMap((test) => {
        const failure = retryFailure(test);
        return failure === undefined
          ? []
          : [{ file, title: test.fullName ?? "a test", failure }];
      });
      score.total = result.assertionResults.length - score.excused.length;
      score.passed = result.assertionResults.filter(
        (test) => test.status === "passed",
      ).length;
      score.broken = result.status === "failed" && score.passed === score.total;
      byFile.set(file, score);
    }
  }
  const scores = [...byFile.values()].sort(
    (a, b) =>
      CONTRACT_PROJECTS.indexOf(a.project as never) -
        CONTRACT_PROJECTS.indexOf(b.project as never) ||
      (a.file < b.file ? -1 : 1),
  );
  const projects = CONTRACT_PROJECTS.map((project): ProjectScore => {
    const own = scores.filter((score) => score.project === project);
    return {
      project,
      files: own.length,
      filesPassing: own.filter(whole).length,
      passed: own.reduce((sum, score) => sum + score.passed, 0),
      total: own.reduce((sum, score) => sum + score.total, 0),
    };
  });
  const failures = scores
    .filter((score) => score.judged && !whole(score))
    .map((score) =>
      !score.reported
        ? `${score.file}: no report names it`
        : score.broken
          ? `${score.file}: the file failed around its tests`
          : score.total === 0 && score.excused.length === 0
            ? `${score.file}: it lists no tests`
            : `${score.file}: ${String(score.passed)} of ${String(score.total)} tests passed`,
    );
  return {
    files: scores,
    projects,
    passed: scores.reduce((sum, score) => sum + score.passed, 0),
    total: scores.reduce((sum, score) => sum + score.total, 0),
    filesPassing: scores.filter(whole).length,
    failures,
    retried: scores.flatMap((score) => score.retried),
    platform,
  };
}

const share = (part: number, whole: number): string =>
  whole === 0 ? "0%" : `${((100 * part) / whole).toFixed(1)}%`;

export function renderScore(score: Score): string {
  const lines = [
    `## Rust contract score (${score.platform})`,
    "",
    `**${String(score.passed)} of ${String(score.total)} tests pass (${share(score.passed, score.total)}).** ${String(score.filesPassing)} of ${String(score.files.length)} test files pass whole.`,
    "",
  ];
  if (score.failures.length === 0) {
    lines.push("Every file passes.", "");
  } else {
    lines.push(
      "Files that do not pass:",
      "",
      ...score.failures.map((failure) => `- ${failure}`),
      "",
    );
  }
  if (score.retried.length > 0) {
    lines.push(
      "Passed only on a retry, counted as passing. A test listed here twice gets an issue and a fix:",
      "",
      ...score.retried.map(
        (test) =>
          `- ${test.file} › ${test.title}: first try failed with ${test.failure}`,
      ),
      "",
    );
  }
  const excused = score.files.flatMap((file) =>
    file.excused.map((test) => `- ${file.file} › ${test}`),
  );
  if (excused.length > 0) {
    lines.push(
      "Skipped for the machine alone, and left out of the count:",
      "",
      ...excused,
      "",
    );
  }
  lines.push(
    "| Project | Files passing | Tests passing |",
    "|---|---|---|",
    ...score.projects.map(
      (p) =>
        `| ${p.project} | ${String(p.filesPassing)} of ${String(p.files)} | ${String(p.passed)} of ${String(p.total)} |`,
    ),
    "",
    "| File | Passing | Judged |",
    "|---|---|---|",
    ...score.files.map(
      (f) =>
        `| ${f.file} | ${f.reported ? `${String(f.passed)} of ${String(f.total)}${f.broken ? " (file failed)" : ""}` : "not reported"} | ${f.judged ? "yes" : "no"} |`,
    ),
    "",
  );
  return lines.join("\n");
}

const annotate = (value: string): string =>
  value.replaceAll("%", "%25").replaceAll("\r", "%0D").replaceAll("\n", "%0A");

export function retryAnnotations(score: Score): string[] {
  return score.retried.map(
    (test) =>
      `::warning file=conformance/${test.file}::${annotate(`flaky test, failed and then passed on retry: ${test.title}: ${test.failure}`)}`,
  );
}
