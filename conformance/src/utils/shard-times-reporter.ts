import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, relative, sep } from "node:path";
import type { Reporter, TestModule } from "vitest/node";

export default class ShardTimes implements Reporter {
  onTestRunEnd(modules: ReadonlyArray<TestModule>): void {
    const target = process.env.MARFA_SHARD_TIMES;
    if (target === undefined || target === "") return;
    const seconds: Record<string, number> = {};
    for (const module of modules) {
      const path = relative(process.cwd(), module.moduleId)
        .split(sep)
        .join("/");
      seconds[path] = module.diagnostic().duration / 1000;
    }
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, `${JSON.stringify(seconds, null, 2)}\n`);
  }
}
