import { setTimeout as sleep } from "node:timers/promises";

/** Polls until `probe` answers something other than `undefined`, with the runner's timeout as the only budget. */
export async function pollUntil<T>(
  what: string | (() => string),
  probe: () => T | undefined | Promise<T | undefined>,
  signal: AbortSignal,
  intervalMs = 100,
): Promise<T> {
  const waitingFor = () =>
    `timed out waiting for ${typeof what === "string" ? what : what()}`;
  // Vitest reports a timed-out test by its timeout alone, so the abort says what it waited for.
  const say = () => console.error(waitingFor());
  signal.addEventListener("abort", say, { once: true });
  try {
    for (;;) {
      if (signal.aborted) throw new Error(waitingFor());
      const found = await probe();
      if (found !== undefined) return found;
      await sleep(intervalMs, undefined, { signal }).catch(() => undefined);
    }
  } finally {
    signal.removeEventListener("abort", say);
  }
}

export async function waitFor<T>(
  what: string,
  probe: () => Promise<T | undefined>,
  timeoutMs = 20_000,
  intervalMs = 100,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = await probe();
    if (found !== undefined) return found;
    if (Date.now() >= deadline) {
      throw new Error(`${what} did not happen within ${String(timeoutMs)}ms`);
    }
    await new Promise((resolve) => setTimeout(resolve, intervalMs));
  }
}
