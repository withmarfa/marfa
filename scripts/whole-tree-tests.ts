// Tests whose verdict depends on a file they do not import, so `vitest --changed` cannot select them.
// Each entry is a substring of a test path; `ci/whole-tree-tests.test.ts` fails on one that matches no file.

// Matched from the repository root.
export const ROOT_FILTERS: readonly string[] = [
  "packages/client/src/client.test.ts",
  "packages/client/scripts/packaging.test.ts",
  "ci/",
];

// Matched from `conformance/`, within the `generators` project. `src/generators/` is left out: it imports what it tests.
export const CONFORMANCE_FILTERS: readonly string[] = [
  "src/utils/",
  ".decision.test.ts",
];
