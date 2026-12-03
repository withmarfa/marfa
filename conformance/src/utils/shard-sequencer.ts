import { relative, sep } from "node:path";
import { BaseSequencer, type TestSpecification } from "vitest/node";
import { RUN_APART, SHARD_SECONDS, UNKNOWN_SECONDS } from "./shard-weights.js";

export function secondsOf(path: string): number {
  return SHARD_SECONDS[path] ?? UNKNOWN_SECONDS;
}

export function assignShards(
  paths: readonly string[],
  count: number,
  seconds: (path: string) => number = secondsOf,
): string[][] {
  const shards: string[][] = Array.from({ length: count }, () => []);
  const loads = new Array<number>(count).fill(0);
  const ordered = [...paths].sort(
    (a, b) => seconds(b) - seconds(a) || (a < b ? -1 : 1),
  );
  for (const path of ordered) {
    const lightest = loads.indexOf(Math.min(...loads));
    shards[lightest]?.push(path);
    loads[lightest] = (loads[lightest] ?? 0) + seconds(path);
  }
  return shards;
}

export function shardLoads(
  shards: readonly (readonly string[])[],
  seconds: (path: string) => number = secondsOf,
): number[] {
  return shards.map((shard) =>
    shard.reduce((total, path) => total + seconds(path), 0),
  );
}

/** Vitest's own `--shard` hashes each path and gives every shard the same number of files; this splits by the time each file takes, and only when `--shard` is given. */
export default class WeightedShards extends BaseSequencer {
  override shard(files: TestSpecification[]): Promise<TestSpecification[]> {
    const { config } = this.ctx;
    if (config.shard === undefined) return Promise.resolve(files);
    const { index, count } = config.shard;
    const pathOf = (file: TestSpecification) =>
      relative(config.root, file.moduleId).split(sep).join("/");
    const paths = files.map(pathOf).filter((path) => !RUN_APART.includes(path));
    const mine = new Set(assignShards(paths, count)[index - 1]);
    return Promise.resolve(files.filter((file) => mine.has(pathOf(file))));
  }
}
