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

/**
 * `pollUntil` for a claim the contract states as a time: the runner's budget still ends a wait that never ends, and an answer that comes after `withinMs` fails with how long it took.
 */
export async function pollWithin<T>(
  withinMs: number,
  what: string | (() => string),
  probe: () => T | undefined | Promise<T | undefined>,
  signal: AbortSignal,
  intervalMs = 100,
): Promise<T> {
  const started = performance.now();
  const found = await pollUntil(what, probe, signal, intervalMs);
  const took = Math.round(performance.now() - started);
  if (took > withinMs) {
    throw new Error(
      `${typeof what === "string" ? what : what()} took ${String(took)}ms, over the ${String(withinMs)}ms allowed`,
    );
  }
  return found;
}
