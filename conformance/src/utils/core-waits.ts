import { setTimeout as sleep } from "node:timers/promises";

/**
 * Waits out the five seconds a folder holds a file that left before it sends the delete (`folder-files/delete-grace`).
 * The core says nothing when the grace ends, so only time shows it has.
 */
export async function pastTheGrace(): Promise<void> {
  await sleep(6_000);
}

/**
 * For what a watch does without saying so, such as a pass or a retry that finds nothing new.
 * Only time shows that some went by; where a later file or request would show it, wait on that.
 */
export async function pastSilentTurns(ms: number): Promise<void> {
  await sleep(ms);
}
