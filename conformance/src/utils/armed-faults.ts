import type { ArmedFault, FreshServer } from "./fresh-server.js";
import { pollUntil } from "./wait.js";

type Faulted = Pick<FreshServer, "faults">;

async function armed(
  server: Faulted,
  name: string,
): Promise<ArmedFault | undefined> {
  return (await server.faults()).find((fault) => fault.name === name);
}

/** How often a fault has acted, or `undefined` when none of that name is armed. */
export async function faultFired(
  server: Faulted,
  name: string,
): Promise<number | undefined> {
  return (await armed(server, name))?.fired;
}

/** How many callers wait at a hold, or `undefined` when none of that name is armed. */
export async function faultWaiting(
  server: Faulted,
  name: string,
): Promise<number | undefined> {
  return (await armed(server, name))?.waiting;
}

export async function untilFired(
  server: Faulted,
  name: string,
  times: number,
  signal: AbortSignal,
): Promise<void> {
  let seen = 0;
  await pollUntil(
    () => `${name} to act ${String(times)} times, after ${String(seen)}`,
    async () => {
      seen = (await faultFired(server, name)) ?? 0;
      return seen >= times ? true : undefined;
    },
    signal,
  );
}
