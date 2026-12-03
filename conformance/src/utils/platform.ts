declare module "vitest" {
  interface TaskMeta {
    onlyOn?: NodeJS.Platform;
    unobservable?: string;
  }
}

/** The Rust score leaves such a test out off a Mac and counts every other skip as not passing. */
export const ON_MACOS = {
  skip: process.platform !== "darwin",
  meta: { onlyOn: "darwin" },
} as const satisfies {
  skip: boolean;
  meta: { onlyOn: NodeJS.Platform };
};
