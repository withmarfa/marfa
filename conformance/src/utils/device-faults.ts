import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

/** Runs a command with a fault a debug build injects (`fault.rs` in the core), at the one moment a fixture cannot time from outside. */
export async function withFault<T>(
  fault: string,
  run: () => Promise<T>,
): Promise<T> {
  process.env.MARFA_TEST_FAULT = fault;
  try {
    return await run();
  } finally {
    delete process.env.MARFA_TEST_FAULT;
  }
}

/** The files of a `gate-*` fault: the command writes `.ready` as it is held, and goes on once `.release` names it. */
export class Gate {
  readonly path: string;

  constructor(
    base: string,
    readonly fault: string,
  ) {
    this.path = join(base, fault);
  }

  get env(): NodeJS.ProcessEnv {
    return { MARFA_TEST_FAULT: `${this.fault}=${this.path}` };
  }

  reached(): number {
    try {
      return Number(readFileSync(`${this.path}.ready`, "utf8").trim()) || 0;
    } catch {
      return 0;
    }
  }

  release(through: number | "all"): void {
    const next = `${this.path}.release.next`;
    writeFileSync(next, String(through));
    renameSync(next, `${this.path}.release`);
  }
}
