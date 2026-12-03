import { writeFileSync } from "node:fs";
import type { Reporter, TestModule } from "vitest/node";

export type FileWindows = Record<string, { start: number; end: number }>;

// Not Vitest's JSON report (5.1.2): its `startTime` and `endTime` bound the tests alone, so `beforeAll` and `afterAll` fall outside them, and a file whose `beforeAll` failed has the run's start for both.
export default class FileWindowsReporter implements Reporter {
  private readonly windows: FileWindows = {};

  onTestModuleQueued(testModule: TestModule): void {
    const now = Date.now();
    this.windows[testModule.moduleId] = { start: now, end: now };
  }

  onTestModuleEnd(testModule: TestModule): void {
    const window = this.windows[testModule.moduleId];
    if (window !== undefined) window.end = Date.now();
  }

  onTestRunEnd(): void {
    const path = process.env.MARFA_FILE_WINDOWS;
    if (path === undefined || path === "") {
      throw new Error("the file windows reporter needs MARFA_FILE_WINDOWS");
    }
    writeFileSync(path, `${JSON.stringify(this.windows)}\n`);
  }
}
