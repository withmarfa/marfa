import { execFileSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { basename } from "node:path";
import { fileURLToPath } from "node:url";

export const JOBS = [
  "quick-checks",
  // The build, typecheck and Workspace tests, which run the `ci/` tests.
  "workspace",
  "lint",
  "core-checks",
  // A pull request only: builds withmarfa/marfa-swift against the binding and `openapi.json` of the change.
  "swift-package",
  "core-checks-linux",
  "core-deny",
  "core-native",
  "core-fault-injection",
  "conformance-offline",
  "rust-contract-server",
  "rust-contract-device",
  "rust-contract-release",
  "rust-contract-macos",
  "mcp-conformance",
  "restore-drill",
  "image",
  "types-freshness",
  "version-fields",
  "clients-freshness",
  // `core-live.yml`, which `ci.yml` calls for a pull request: the live tests and the Node module, on Linux.
  "core",
  // The part of `core-live.yml` that needs a Mac: the folder watch and the Swift package.
  "core-macos",
] as const;

export type Job = (typeof JOBS)[number];

const ALL: readonly Job[] = JOBS;

const SERVER_SHARDS: readonly Job[] = ["rust-contract-server"];

const DEVICE_SHARDS: readonly Job[] = ["rust-contract-device"];

const RELEASE: Job = "rust-contract-release";

const CONTRACT_SHARDS: readonly Job[] = [...SERVER_SHARDS, ...DEVICE_SHARDS];

const RUST_SERVER: readonly Job[] = [
  ...CONTRACT_SHARDS,
  "rust-contract-release",
  "mcp-conformance",
  "restore-drill",
];

const RUST_LINUX: readonly Job[] = [
  "core-checks-linux",
  "conformance-offline",
  ...RUST_SERVER,
];

const DEVICE_LINUX: readonly Job[] = [
  "core-checks-linux",
  "conformance-offline",
  ...DEVICE_SHARDS,
];

const ENRICHMENT: readonly Job[] = ["core-native", "core-fault-injection"];

const CONTRACT: readonly Job[] = ["conformance-offline", ...CONTRACT_SHARDS];

const FIXTURES: readonly Job[] = ["workspace", ...CONTRACT];

// `core-macos` runs wherever `core` and `core-checks` both do, so a change with no Apple side never waits for a Mac.
const MACOS: readonly Job[] = ["core-checks", "core-macos"];

const RUST: readonly Job[] = [...RUST_LINUX, "core", ...MACOS];

const DEVICE: readonly Job[] = [...DEVICE_LINUX, "core", ...MACOS];

const WORKSPACE: readonly Job[] = [
  "workspace",
  ...CONTRACT,
  "rust-contract-release",
  "mcp-conformance",
  "restore-drill",
  "types-freshness",
  "version-fields",
  "clients-freshness",
];

// First match wins; a path no rule names runs every job.
export const RULES: readonly (readonly [RegExp, readonly Job[]])[] = [
  [/^scripts\/ci-required\.ts$/, ALL],
  [/^\.github\/workflows\/ci\.yml$/, ALL],
  [
    /^\.github\/workflows\/core-live\.yml$/,
    ["workspace", "core", "core-macos"],
  ],
  [/^\.github\/workflows\/advisories\.yml$/, ["workspace", "core-deny"]],
  // `ci/` tests read every workflow.
  [/^\.github\/workflows\//, ["workspace"]],
  [
    /^\.github\/actions\/native-build-image\//,
    ["core-native", "image", ...RUST_SERVER],
  ],
  [
    /^\.github\/actions\/rust-toolchain\//,
    [
      ...RUST,
      ...ENRICHMENT,
      "swift-package",
      "image",
      "version-fields",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  [
    /^\.github\/(ISSUE_TEMPLATE\/|codeql\/|dependabot\.yml$|actionlint\.yaml$)/,
    [],
  ],
  [/^\.gitattributes$/, ALL],

  // Fixtures and unit tests of the Rust server read these chapters while they run.
  [
    /^conformance\/spec\/errors\.md$/,
    ["workspace", "conformance-offline", "core-checks-linux", ...SERVER_SHARDS],
  ],
  [
    /^conformance\/spec\/coverage\.md$/,
    ["workspace", "conformance-offline", ...SERVER_SHARDS],
  ],
  [
    /^conformance\/spec\/device\.md$/,
    ["workspace", "conformance-offline", ...DEVICE_SHARDS],
  ],
  [
    /^conformance\/spec\/(instance|housekeeping)\.md$/,
    ["workspace", "conformance-offline", "core-checks-linux"],
  ],
  [/^conformance\/spec\//, ["workspace", "conformance-offline"]],
  // Read by unit tests of the core and by the compliance and device fixtures.
  [
    /^conformance\/fixtures\/item-display\.json$/,
    ["core-checks-linux", "conformance-offline", ...CONTRACT_SHARDS],
  ],
  // Read by unit tests of the core and of the Node binding.
  [
    /^conformance\/fixtures\/filter-expressions\.json$/,
    ["core-checks-linux", "core"],
  ],
  // Read by unit tests of the core and by the compliance fixture for title lookups.
  [
    /^conformance\/fixtures\/name-fold\.json$/,
    ["core-checks-linux", ...SERVER_SHARDS],
  ],
  // A unit test in `marfa-cli` holds it to the command tree.
  [/^core\/marfa-cli\/COMMANDS\.md$/, ["core-checks-linux"]],
  // A unit test in `marfa-cli` holds it to the variables the binary reads.
  [/^core\/TELEMETRY\.md$/, ["core-checks-linux"]],
  // `ci/access-words.test.ts` holds its access words to the CLI and the server.
  [/^GLOSSARY\.md$/, ["workspace"]],
  [
    /^core\/marfa-rules\/icons\/icon-set-[\w-]+\.json$/,
    [
      "workspace",
      "conformance-offline",
      "types-freshness",
      "clients-freshness",
      ...RUST,
    ],
  ],
  // Before the Markdown rule, so a note left in the folder reaches the freshness job.
  [/^core\/marfa-rules\/icons\//, ["types-freshness"]],
  [
    /^core\/marfa-rules\/types\/shipped-shapes\.sha256$/,
    ["types-freshness", "core", ...RUST_LINUX],
  ],
  // Before the Markdown rule: the writer refuses a Markdown file beside a definition.
  [
    /^core\/marfa-rules\/types\/(?!README\.md$)/,
    [
      "workspace",
      "types-freshness",
      "clients-freshness",
      "core",
      ...RUST_LINUX,
    ],
  ],
  [
    /^(?!(.*\/)?(fixtures|__fixtures__|testdata)\/)(?!packages\/client\/src\/generated\/).*\.md$/i,
    [],
  ],
  // `ci/env-example.test.ts` holds it to the contract's settings table.
  [/^\.env\.example$/, ["workspace"]],
  [/^LICENSE$/, []],
  [/^assets\//, []],
  [/^\.(agents|claude|codex|githooks)\//, []],

  // `ci/test-hooks-release.test.ts` reads it.
  [/^deploy\/Dockerfile$/, ["workspace", "image"]],
  [/^deploy\//, []],

  [/^packages\/client\//, ["workspace", "clients-freshness"]],

  [/^conformance\/scripts\/restore-drill\.ts$/, ["workspace", "restore-drill"]],
  [
    /^conformance\/scripts\/mcp-conformance\.ts$/,
    ["workspace", "mcp-conformance"],
  ],
  [
    /^conformance\/scripts\/rust-score\.ts$/,
    ["workspace", "conformance-offline", ...CONTRACT_SHARDS, RELEASE],
  ],
  // Off the gate: `benchmarks.yml` runs them.
  [
    /^conformance\/src\/suites\/(load|performance|hydration)\//,
    ["workspace", "conformance-offline"],
  ],
  [
    /^conformance\/src\/suites\/compliance\/hook-free-server\.test\.ts$/,
    ["workspace", "conformance-offline", ...SERVER_SHARDS, RELEASE],
  ],
  // `cli/server-run-updates.test.ts` reads this dump by path too.
  [
    /^conformance\/src\/suites\/compliance\/fixtures\/database-v0\.0\.90\.sql$/,
    ["workspace", "conformance-offline", ...CONTRACT_SHARDS],
  ],
  [
    /^conformance\/src\/suites\/(compliance|correctness|sync)\//,
    ["workspace", "conformance-offline", ...SERVER_SHARDS],
  ],
  [
    /^conformance\/src\/(suites\/(cli|device)|device)\//,
    ["workspace", "conformance-offline", ...DEVICE_SHARDS],
  ],
  [/^conformance\/src\/suites\//, ["workspace", ...CONTRACT]],
  // Only `benchmarks.yml` runs the driver.
  [
    /^conformance\/(src\/utils|scripts)\/scale\//,
    ["workspace", "conformance-offline"],
  ],
  [
    /^conformance\/src\/utils\/(.*\/)?[^/]*\.harness\.test\.ts$/,
    ["workspace", "mcp-conformance"],
  ],
  [
    /^conformance\/src\/utils\/(.*\/)?[^/]*\.test\.ts$/,
    ["workspace", "conformance-offline"],
  ],
  [
    /^conformance\/src\/utils\/(approval-form|control-request|device-check|fresh-server|server-process|socket-root|stale-folders|target|temp-folder|wait)\.ts$/,
    [...FIXTURES, "restore-drill", "mcp-conformance", RELEASE],
  ],
  [
    /^conformance\/src\/utils\/archive\.ts$/,
    [...FIXTURES, "restore-drill", RELEASE],
  ],
  [/^conformance\/src\/utils\/drill\.ts$/, [...FIXTURES, "restore-drill"]],
  [
    /^conformance\/src\/utils\/shard-(sequencer|weights)\.ts$/,
    [...FIXTURES, "mcp-conformance", RELEASE],
  ],
  [
    /^conformance\/src\/utils\/(moved-clock|status-declarations|tuning)\.ts$/,
    [...FIXTURES, "mcp-conformance"],
  ],
  [
    /^conformance\/src\/utils\/(platform|plugin-connector|fresh-server-teardown|temp-folder-teardown|rust-score)\.ts$/,
    [...FIXTURES, RELEASE],
  ],
  [
    /^conformance\/src\/utils\/stage-logs\.ts$/,
    [...FIXTURES, "mcp-conformance", RELEASE],
  ],
  [/^conformance\/src\/utils\//, FIXTURES],
  [
    /^conformance\/src\/client\//,
    [...FIXTURES, "restore-drill", "mcp-conformance", RELEASE],
  ],
  [/^conformance\/src\//, ["workspace", ...CONTRACT]],
  [
    /^conformance\//,
    ["workspace", ...CONTRACT, RELEASE, "restore-drill", "mcp-conformance"],
  ],

  // `ci/` tests read the contract version the core is generated with.
  [
    /^core\/marfa-rules\/src\/(builtin_catalog\.json|contract\.rs)$/,
    [...RUST_LINUX, "core", "clients-freshness", "workspace"],
  ],
  // The freshness jobs build the rules crate, so what it is built with reaches them.
  [
    /^core\/Cargo\.toml$/,
    [
      ...RUST,
      ...ENRICHMENT,
      "image",
      "workspace",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  // `version-fields` installs the compiler too.
  [
    /^core\/rust-toolchain\.toml$/,
    [
      ...RUST,
      ...ENRICHMENT,
      "swift-package",
      "image",
      "version-fields",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  // `ci/jiff-tzdb-pin.test.ts` reads this lockfile and the Swift crate's.
  [
    /^core\/Cargo\.lock$/,
    [
      ...RUST,
      ...ENRICHMENT,
      "image",
      "version-fields",
      "workspace",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  [
    /^core\/\.cargo\//,
    [
      ...RUST,
      ...ENRICHMENT,
      "image",
      "workspace",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  // The freshness jobs run the rules crate's tests under nextest.
  [
    /^core\/\.config\//,
    [
      "core-checks",
      "core-checks-linux",
      "core-fault-injection",
      "core",
      "core-macos",
      "workspace",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  // It can hide a file the client generator writes from the freshness check's `git status`.
  [/^core\/\.gitignore$/, ["clients-freshness"]],
  [
    /^core\/scripts\/test-limits\.sh$/,
    [
      "core-checks",
      "core-checks-linux",
      "core-fault-injection",
      "core",
      "core-macos",
      "workspace",
      "types-freshness",
      "clients-freshness",
    ],
  ],
  // Only the Linux job proves the Node binding; both jobs boot a server.
  [/^core\/scripts\/binding-proof\.sh$/, ["core"]],
  [/^core\/scripts\/(server-up|server-down|seed)\.sh$/, ["core", "core-macos"]],
  [
    /^core\/scripts\//,
    ["core-checks", "core-checks-linux", "core", "core-macos"],
  ],
  // `ci/` tests read the manifest and the lockfile: the budget and the `jiff-tzdb` pin.
  [
    /^core\/bindings\/swift\/(Cargo\.(toml|lock)|\.config\/)/,
    ["core-checks", "core", "core-macos", "workspace", "swift-package"],
  ],
  [
    /^core\/bindings\/swift\//,
    ["core-checks", "core", "core-macos", "swift-package"],
  ],
  [/^core\/bindings\/node\/(test|scripts)\//, ["core"]],
  // The device fixtures drive a debug build that `napi build` makes from these.
  [
    /^core\/bindings\/node\/(package\.json|pnpm-lock\.yaml)$/,
    ["core", ...DEVICE_SHARDS],
  ],
  [/^core\/bindings\/node\/(index\.js|index\.d\.ts|tsconfig\.json)$/, ["core"]],
  [
    /^core\/bindings\/node\/(src\/|Cargo\.toml$|build\.rs$)/,
    [
      "core-checks",
      "core-checks-linux",
      "core",
      "core-macos",
      ...DEVICE_SHARDS,
    ],
  ],
  [
    /^core\/bindings\//,
    ["core-checks", "core-checks-linux", "core", "core-macos"],
  ],
  [
    /^core\/marfa-enrichment\/native\//,
    ["core-native", "image", ...RUST_SERVER],
  ],
  [
    /^core\/marfa-enrichment\/(src\/isolated\/|tests\/|build\.rs$|Cargo\.toml$)/,
    [...RUST, ...ENRICHMENT],
  ],
  [/^core\/marfa-enrichment\//, [...RUST_LINUX, ...ENRICHMENT]],
  [/^core\/marfa-acl\//, RUST],
  [/^core\/marfa-allocator\//, RUST],
  [/^core\/marfa-tls\//, RUST],
  // Only `release-proofs.yml` runs it; no other program is built from it.
  [/^core\/marfa-proof\/examples\//, ["core-checks-linux"]],
  // The server, the command line and the Swift crate are built from it.
  [/^core\/marfa-proof\//, [...RUST, "swift-package"]],
  [
    /^core\/marfa-server\/src\/(main|control_socket|app\/metrics|http\/patience|open_files|private_files)\.rs$/,
    ["core-checks", "core-checks-linux", ...RUST_SERVER],
  ],
  [
    /^core\/marfa-server\/src\/db\/reader\.rs$/,
    ["core-checks", "core-checks-linux", ...RUST_SERVER],
  ],
  [
    /^core\/marfa-server\/src\/(folder_lock|db\/open)\.rs$/,
    ["core-checks", "core-checks-linux", ...RUST_SERVER],
  ],
  [
    /^core\/marfa-server\/src\/app\/blobs\/(folder|disk)\.rs$/,
    ["core-checks", "core-checks-linux", ...RUST_SERVER],
  ],
  // The settings are what the Dockerfile's environment names.
  [
    /^core\/marfa-server\/src\/settings\//,
    ["core-checks-linux", ...RUST_SERVER, "image"],
  ],
  // `ci/access-words.test.ts` holds the approval pages' access words to the glossary.
  [
    /^core\/marfa-server\/src\/app\/oauth\/words\.rs$/,
    ["workspace", "core-checks-linux", ...RUST_SERVER],
  ],
  // `coverage-unpublished.test.ts` reads this list of routes.
  [
    /^core\/marfa-server\/src\/http\/document\.rs$/,
    ["core-checks-linux", "conformance-offline", ...RUST_SERVER],
  ],
  // The one live test that drives the folder watch, which uses another watcher on a Mac.
  [
    /^core\/marfa-core\/tests\/live_folders\.rs$/,
    ["core-checks-linux", "core", "core-macos"],
  ],
  [/^core\/[^/]+\/tests\/live[^/]*\.rs$/, ["core-checks-linux", "core"]],
  // `cargo build` makes the program from `src/` and the manifest, so only the core's own checks run these.
  [/^core\/marfa-server\/tests\//, ["core-checks-linux"]],
  [/^core\/marfa-server\//, ["core-checks-linux", ...RUST_SERVER]],
  [
    /^core\/[^/]+\/tests\//,
    ["core-checks", "core-checks-linux", "core", "core-macos"],
  ],
  [
    /^core\/marfa-rules\/(examples\/|Cargo\.toml$)/,
    [...RUST, "types-freshness", "clients-freshness"],
  ],
  [/^core\/[^/]+\/Cargo\.toml$/, RUST],
  // `ci/access-words.test.ts` holds the CLI's access words to the glossary.
  [/^core\/marfa-cli\/src\/access\.rs$/, [...DEVICE, "workspace"]],
  [
    /^core\/(marfa-cli\/|marfa-core\/src\/(folder\/|tests\/|watch\.rs$|file_cache\.rs$|lock\.rs$|priority\.rs$|blob\.rs$|lib\.rs$|(open|types|streams|holds|item_reads|sending|write|edge_writes|files|forgetting_named_tests)\.rs$|stop_tests\.rs$|damage_tests\.rs$|directory[^/]*$))/,
    DEVICE,
  ],
  [/^core\/marfa-core\/src\//, [...DEVICE_LINUX, "core"]],
  // The freshness jobs write the catalog and the digest from its rules.
  [
    /^core\/marfa-rules\/src\/folder_access\.rs$/,
    [...RUST, "types-freshness", "clients-freshness"],
  ],
  [
    /^core\/marfa-rules\/src\//,
    [...RUST_LINUX, "core", "types-freshness", "clients-freshness"],
  ],
  [/^core\/marfa-telemetry\/src\/process\.rs$/, RUST],
  [/^core\//, RUST_LINUX],

  // The package's generated client and wire types are written from it.
  [
    /^openapi\.json$/,
    [
      "workspace",
      "swift-package",
      "core-checks-linux",
      ...CONTRACT,
      RELEASE,
      "mcp-conformance",
      "restore-drill",
      "image",
      "clients-freshness",
    ],
  ],

  [/^scripts\/check-image\.sh$/, ["workspace", "image"]],
  [/^scripts\/cargo-deny\.sh$/, ["workspace", "core-deny"]],
  [
    /^scripts\/release\/((build|pack)-programs\.sh|(archive-server|no-test-hooks|prove-folder)\.sh|fetch-cloudflared\.sh|cloudflared(-pins\.sh|-modules\.sh|-licences\.txt|\.txt))$/,
    ["workspace", "image"],
  ],
  [/^ci\//, ["workspace"]],
  [/^scripts\/generate-core-contract\.ts$/, ["workspace", "clients-freshness"]],
  [/^scripts\/icon-sets(\.test)?\.(sh|txt)$/, ["workspace", "types-freshness"]],
  [/^scripts\//, ["workspace"]],

  [
    /^(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|tsconfig\.base\.json)$/,
    WORKSPACE,
  ],
  [/^eslint\.config\.js$/, ["workspace"]],
  [/^vitest\.config\.ts$/, ["workspace", "version-fields"]],
  // The conformance config and its server script import it too.
  [
    /^vitest\.(shared|flaky-reporter)\.ts$/,
    [
      "workspace",
      "version-fields",
      ...CONTRACT,
      RELEASE,
      "restore-drill",
      "mcp-conformance",
    ],
  ],
  // Prettier skips what Git ignores, and a freshness check that asks `git status` cannot see an ignored file.
  [/^\.gitignore$/, ["workspace", "types-freshness", "clients-freshness"]],
  [/^\.prettierignore$/, []],
];

// Copy of the `ignores` in eslint.config.js; ci/ci-required.test.ts holds them equal.
export const ESLINT_IGNORED =
  /^(core|conformance)\/|^packages\/client\/(src\/generated|consumers)\/|(^|\/)(dist|coverage|node_modules|_local|_tmp|_ignore)\/|^\.claude\/worktrees\//;

function linted(path: string): boolean {
  return /\.[cm]?[jt]sx?$/.test(path) && !ESLINT_IGNORED.test(path);
}

const LINT_SETTINGS =
  /(^|\/)(package\.json|tsconfig[^/]*\.json)$|^(pnpm-lock|pnpm-workspace)\.yaml$/;

const LINT_IMPORTED =
  /^(conformance\/(vitest\.config\.ts|scripts\/(catalogue-sources|mcp-conformance)\.ts|src\/utils\/(catalogue-tables|rust-score|shard-sequencer|shard-weights|socket-root|target|temp-folder)\.ts)|packages\/client\/src\/generated\/.+)$/;

function lintReads(path: string): boolean {
  if (path.startsWith("core/")) return false;
  if (LINT_SETTINGS.test(path)) return true;
  return linted(path) || LINT_IMPORTED.test(path);
}

function versioned(path: string): boolean {
  return (
    ["package.json", "Cargo.toml", "Cargo.lock"].includes(basename(path)) ||
    /^(packages|core)\/.+\/README[^/]*$/i.test(path) ||
    path === "core/marfa-rules/src/contract.rs" ||
    path === "ci/version-fields.test.ts"
  );
}

function readsDependencies(path: string): boolean {
  return /^core\/(deny\.toml|rust-toolchain\.toml|(bindings\/(node|swift)\/|[^/]+\/)?Cargo\.(toml|lock))$/.test(
    path,
  );
}

// Advisories change without a commit, so `Rust dependencies` checks them only
// for a change that can add one, and `advisories.yml` checks them each day.
export function advisoriesDue(paths: readonly string[]): boolean {
  return (
    paths.length === 0 ||
    paths.some(
      (path) =>
        readsDependencies(path) ||
        path === "scripts/cargo-deny.sh" ||
        path === ".github/workflows/advisories.yml",
    )
  );
}

export const DRAFT_JOBS: readonly Job[] = [
  "quick-checks",
  "workspace",
  "lint",
  "types-freshness",
  "version-fields",
];

export interface Shard {
  name: string;
  slug: string;
  args: string;
  lane: "rust-contract-server" | "rust-contract-device";
  binary: boolean;
  module: boolean;
  statuses: boolean;
}

const split = (
  project: string,
  count: number,
  lane: Shard["lane"],
  rest: Pick<Shard, "binary" | "module"> & Partial<Pick<Shard, "statuses">>,
): Shard[] =>
  Array.from({ length: count }, (_, i) => ({
    name: `${project} ${String(i + 1)}/${String(count)}`,
    slug: `${project}-${String(i + 1)}`,
    args: `--project ${project} --shard=${String(i + 1)}/${String(count)}`,
    lane,
    statuses: false,
    ...rest,
  }));

export const SHARDS: readonly Shard[] = [
  {
    name: "correctness and sync",
    slug: "correctness-sync",
    args: "--project correctness --project sync",
    lane: "rust-contract-server",
    binary: false,
    module: false,
    statuses: true,
  },
  ...split("compliance", 10, "rust-contract-server", {
    binary: false,
    module: false,
    statuses: true,
  }),
  ...split("cli", 2, "rust-contract-device", {
    binary: true,
    module: false,
    statuses: true,
  }),
  ...split("device", 10, "rust-contract-device", {
    binary: true,
    module: true,
  }),
];

export function shardsFor(answer: Record<Job, boolean>): Shard[] {
  return SHARDS.filter((shard) => answer[shard.lane]);
}

export function projectsOf(shards: readonly Shard[]): string[] {
  return [
    ...new Set(
      shards.flatMap(({ args }) =>
        [...args.matchAll(/--project (\w+)/g)].map((match) => match[1] ?? ""),
      ),
    ),
  ];
}

export function affected(path: string): Set<Job> {
  const rule = RULES.find(([pattern]) => pattern.test(path));
  const jobs = new Set<Job>(rule ? rule[1] : ALL);
  if (versioned(path)) jobs.add("version-fields");
  if (readsDependencies(path)) jobs.add("core-deny");
  if (linted(path)) jobs.add("workspace");
  if (lintReads(path)) jobs.add("lint");
  jobs.add("quick-checks");
  return jobs;
}

export function classify(paths: readonly string[]): Record<Job, boolean> {
  const jobs = new Set<Job>(paths.length === 0 ? ALL : []);
  for (const path of paths) {
    for (const job of affected(path)) jobs.add(job);
  }
  return Object.fromEntries(JOBS.map((job) => [job, jobs.has(job)])) as Record<
    Job,
    boolean
  >;
}

export function forDraft(answer: Record<Job, boolean>): Record<Job, boolean> {
  return Object.fromEntries(
    JOBS.map((job) => [job, DRAFT_JOBS.includes(job) && answer[job]]),
  ) as Record<Job, boolean>;
}

export function forHeld(): Record<Job, boolean> {
  return Object.fromEntries(JOBS.map((job) => [job, false])) as Record<
    Job,
    boolean
  >;
}

export const NIGHTLY_JOBS: readonly Job[] = [
  "rust-contract-macos",
  "core-checks",
];

export function forNightly(): Record<Job, boolean> {
  return Object.fromEntries(
    JOBS.map((job) => [job, NIGHTLY_JOBS.includes(job)]),
  ) as Record<Job, boolean>;
}

export function documentationOnly(answer: Record<Job, boolean>): boolean {
  return JOBS.every((job) => job === "quick-checks" || !answer[job]);
}

interface PullRequestEvent {
  pull_request: {
    draft?: boolean;
    base: { sha: string };
    head: { sha: string };
  };
}

interface PushEvent {
  before: string;
  after: string;
  forced?: boolean;
}

interface WorkflowRun {
  id?: number;
  display_title?: string | null;
  event: string;
  head_branch: string | null;
  head_sha: string;
  conclusion: string | null;
}

interface JobResult {
  name: string;
  status: string;
  conclusion: string | null;
  completed_at: string | null;
}

const COMMIT = /^[a-f0-9]{40}$/;

export const NIGHTLY_RUN_NAME = "Nightly run";

const MACOS_JOB = "Core checks";

const LOOKBACK_COMMITS = 60;

const MAX_RUN_READS = 10;
const MAX_JOB_PAGES = 5;

function readEvent(): unknown {
  return JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH ?? "", "utf8"));
}

function nightlyDispatched(): boolean {
  const { inputs } = readEvent() as { inputs?: { nightly?: unknown } | null };
  return String(inputs?.nightly) === "true";
}

// `--no-renames`: moving code into a documentation path must still count the deletion.
function changedPaths(from: string, to: string, range: "..." | ".."): string[] {
  if (!COMMIT.test(from) || !COMMIT.test(to)) {
    throw new Error("Missing commit IDs");
  }
  return execFileSync(
    "git",
    ["diff", "--name-only", "--no-renames", "-z", `${from}${range}${to}`, "--"],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  )
    .split("\0")
    .filter(Boolean);
}

function whereAmI(): { workflow: string; repository: string } {
  const workflow = /\.github\/workflows\/([^/@]+)@/.exec(
    process.env.GITHUB_WORKFLOW_REF ?? "",
  )?.[1];
  const repository = process.env.GITHUB_REPOSITORY ?? "";
  if (workflow === undefined || !/^[\w.-]+\/[\w.-]+$/.test(repository)) {
    throw new Error("Missing workflow or repository");
  }
  return { workflow, repository };
}

function api(path: string): unknown {
  return JSON.parse(
    execFileSync("gh", ["api", path], {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
    }),
  );
}

function passed(commit: string): boolean {
  const { workflow, repository } = whereAmI();
  const { workflow_runs: runs } = api(
    `repos/${repository}/actions/workflows/${workflow}/runs?head_sha=${commit}&status=success&per_page=100`,
  ) as { workflow_runs: WorkflowRun[] };
  return runs.some(
    (run) =>
      run.head_sha === commit &&
      run.conclusion === "success" &&
      run.display_title !== NIGHTLY_RUN_NAME &&
      ((run.event === "push" && run.head_branch === "main") ||
        run.event === "workflow_dispatch"),
  );
}

export function macosVerdict(
  jobs: readonly JobResult[],
): "success" | "failure" | "none" {
  const done = jobs.filter(
    (job) =>
      job.name === MACOS_JOB &&
      job.status === "completed" &&
      (job.conclusion === "success" || job.conclusion === "failure"),
  );
  const successes = done.filter((job) => job.conclusion === "success");
  const failures = done.filter((job) => job.conclusion === "failure");
  if (failures.length === 0) return successes.length === 0 ? "none" : "success";
  const replaced = failures.every((failure) =>
    successes.some(
      (success) =>
        failure.completed_at !== null &&
        success.completed_at !== null &&
        success.completed_at > failure.completed_at,
    ),
  );
  return replaced ? "success" : "failure";
}

function jobsOf(repository: string, run: number): JobResult[] {
  const jobs: JobResult[] = [];
  for (let page = 1; page <= MAX_JOB_PAGES; page++) {
    const body = api(
      `repos/${repository}/actions/runs/${String(run)}/jobs?filter=all&per_page=100&page=${String(page)}`,
    ) as { total_count: number; jobs: JobResult[] };
    if (!Array.isArray(body.jobs) || typeof body.total_count !== "number") {
      throw new Error("Unreadable jobs");
    }
    jobs.push(...body.jobs);
    if (jobs.length >= body.total_count) return jobs;
    if (body.jobs.length === 0) break;
  }
  throw new Error("Too many jobs to read");
}

function coveringCommit(from: string): string | undefined {
  const { workflow, repository } = whereAmI();
  const body = api(
    `repos/${repository}/actions/workflows/${workflow}/runs?branch=main&exclude_pull_requests=true&per_page=100`,
  ) as { workflow_runs: WorkflowRun[] };
  if (!Array.isArray(body.workflow_runs)) throw new Error("Unreadable runs");
  const byCommit = new Map<string, number[]>();
  for (const run of body.workflow_runs) {
    if (
      run.head_branch !== "main" ||
      !["push", "schedule", "workflow_dispatch"].includes(run.event) ||
      typeof run.id !== "number"
    ) {
      continue;
    }
    byCommit.set(run.head_sha, [...(byCommit.get(run.head_sha) ?? []), run.id]);
  }
  const ancestors = execFileSync(
    "git",
    ["rev-list", `--max-count=${String(LOOKBACK_COMMITS)}`, from, "--"],
    { encoding: "utf8" },
  )
    .split("\n")
    .filter(Boolean);
  let reads = 0;
  for (const commit of ancestors) {
    const runs = byCommit.get(commit);
    if (runs === undefined) continue;
    const jobs: JobResult[] = [];
    for (const run of runs) {
      if (++reads > MAX_RUN_READS) throw new Error("Too many runs to read");
      jobs.push(...jobsOf(repository, run));
    }
    const verdict = macosVerdict(jobs);
    if (verdict === "success") return commit;
    if (verdict === "failure") return undefined;
  }
  return undefined;
}

function isAncestor(ancestor: string, commit: string): boolean {
  try {
    execFileSync("git", ["merge-base", "--is-ancestor", ancestor, commit]);
    return true;
  } catch {
    return false;
  }
}

function macosCovered(after: string): string | undefined {
  try {
    // From the pushed commit itself: a rerun must see an earlier failed attempt.
    const covering = coveringCommit(after);
    if (covering === undefined) {
      console.log("No earlier pass of Core checks covers this push.");
      return undefined;
    }
    if (!isAncestor(covering, after)) return undefined;
    const paths = changedPaths(covering, after, "..");
    if (paths.length === 0 || classify(paths)["core-checks"]) {
      console.log(
        `Core checks passed on ${covering}, but a path since reaches it.`,
      );
      return undefined;
    }
    return covering;
  } catch {
    console.log("Could not look up earlier Core checks runs.");
    return undefined;
  }
}

interface Plan {
  jobs: Record<Job, boolean>;
  advisories: boolean;
}

function forPush(event: PushEvent): Plan {
  const all = classify([]);
  if (event.forced === true || /^0+$/.test(event.before)) {
    console.log("A first or forced push; running every job.");
    return { jobs: all, advisories: true };
  }
  const paths = changedPaths(event.before, event.after, "..");
  const answer = classify(paths);
  if (!documentationOnly(answer)) {
    const covering = answer["core-checks"]
      ? undefined
      : macosCovered(event.after);
    if (covering === undefined) {
      // A path that reaches Core checks needs no lookup, so only the paths decide.
      return {
        jobs: all,
        advisories: answer["core-checks"] ? advisoriesDue(paths) : true,
      };
    }
    console.log(
      `Core checks passed on ${covering} and nothing since reaches it.`,
    );
    return {
      jobs: { ...all, "core-checks": false },
      advisories: advisoriesDue(paths),
    };
  }
  if (!passed(event.before)) {
    console.log(
      `This workflow has not passed on ${event.before}; running every job.`,
    );
    return { jobs: all, advisories: true };
  }
  console.log(
    `Only documentation changed since ${event.before}, which passed.`,
  );
  return { jobs: answer, advisories: advisoriesDue(paths) };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  let answer = classify([]);
  let advisories = true;
  let draft = false;
  const held =
    process.env.GITHUB_EVENT_NAME === "pull_request" &&
    process.env.GITHUB_ACTOR === "dependabot[bot]";
  try {
    if (held) {
      answer = forHeld();
      advisories = false;
    } else if (process.env.GITHUB_EVENT_NAME === "pull_request") {
      const event = readEvent() as PullRequestEvent;
      draft = event.pull_request.draft === true;
      const paths = changedPaths(
        event.pull_request.base.sha,
        event.pull_request.head.sha,
        "...",
      );
      answer = classify(paths);
      advisories = advisoriesDue(paths);
    } else if (process.env.GITHUB_EVENT_NAME === "push") {
      const event = readEvent() as PushEvent;
      ({ jobs: answer, advisories } = forPush(event));
    } else if (process.env.GITHUB_EVENT_NAME === "schedule") {
      answer =
        process.env.NIGHTLY_COVERED === "true" ? forHeld() : forNightly();
      advisories = false;
    } else if (
      process.env.GITHUB_EVENT_NAME === "workflow_dispatch" &&
      nightlyDispatched()
    ) {
      answer = forNightly();
      advisories = false;
    }
  } catch {
    console.log("Could not classify the change; running every job.");
    advisories = true;
  }
  if (draft) answer = forDraft(answer);
  const shards = shardsFor(answer);
  appendFileSync(
    process.env.GITHUB_OUTPUT ?? "",
    JOBS.map((job) => `${job}=${String(answer[job])}\n`).join("") +
      `core-advisories=${String(advisories)}\n` +
      `full=${String(!draft && !held)}\n` +
      `rust-shards=${JSON.stringify({ include: shards })}\n` +
      `rust-projects=${projectsOf(shards).join(",")}\n`,
  );
  for (const job of JOBS) {
    console.log(`${answer[job] ? "runs " : "skips"} ${job}`);
  }
  console.log(
    `runs ${String(shards.length)} of ${String(SHARDS.length)} shards`,
  );
}
