import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, vi } from "vitest";
import {
  BindingDevice,
  type BindingFolder,
  type BindingFolderEvent,
  type Subscription,
} from "../../device/binding-adapter.js";
import {
  folderHarness,
  requireModule,
  KEY,
  type FolderHarness,
} from "./harness.js";
import { settingsFile } from "./folders.shared.js";

const SECOND = 1_000;

export interface BindingFolderHarness extends FolderHarness {
  device: BindingDevice;
  bound: BindingFolder;
}

export async function openBindingFolder(
  harness: FolderHarness,
): Promise<BindingFolderHarness> {
  const device = await BindingDevice.start({
    module: requireModule(),
    store: join(harness.dir, "..", "binding.sqlite"),
    url: harness.server.url,
    key: KEY,
    registry: harness.registry,
  });
  await device.clock.manual();
  return {
    ...harness,
    device,
    bound: device.folder(harness.dir),
    stop: async () => {
      await device.close();
      await harness.stop();
    },
  };
}

export async function bindingFolderHarness(
  label: string,
  options: Parameters<typeof folderHarness>[1] = {},
): Promise<BindingFolderHarness> {
  const harness = await folderHarness(label, options);
  try {
    return await openBindingFolder(harness);
  } catch (error) {
    await harness.stop();
    throw error;
  }
}

/** Observes an event; the deadline only bounds a failed fixture. */
export async function folderTold(
  watch: Subscription<BindingFolderEvent>,
  kind: BindingFolderEvent["kind"],
  count = 1,
): Promise<void> {
  await vi.waitFor(
    () => {
      expect(watch.kinds.filter((one) => one === kind)).toHaveLength(count);
    },
    { timeout: 10_000, interval: 10 },
  );
}

/** Advances one registered engine wait, never the system clock. */
export async function folderTick(
  device: BindingDevice,
  ms?: number,
): Promise<void> {
  let left = 0;
  await vi.waitFor(
    async () => {
      const waits = await device.clock.waits();
      expect(waits.length).toBeGreaterThan(0);
      left = Math.min(
        ...waits.flatMap((wait) => (wait.leftMs === null ? [] : [wait.leftMs])),
      );
    },
    { timeout: 10_000, interval: 10 },
  );
  await device.clock.advance(ms ?? left);
}

/** Moves the clock a second at a time, letting the watch take each step. */
export async function seconds(
  harness: BindingFolderHarness,
  count: number,
): Promise<void> {
  for (let second = 0; second < count; second += 1) {
    await harness.device.clock.advance(SECOND);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

export function passes(harness: BindingFolderHarness): Promise<number> {
  return harness.device.hooks.reached("folder-pass-start");
}

/** File changes the watch has taken as the folder's own to answer; one pass may answer each. */
export function changes(harness: BindingFolderHarness): Promise<number> {
  return harness.device.hooks.reached("folder-file-changed");
}

/** Returns when no pass is running, so the clock does not move under one. */
export function between(harness: BindingFolderHarness): Promise<void> {
  const { hooks } = harness.device;
  return vi.waitFor(
    async () => {
      expect(await hooks.reached("folder-pass-ended")).toBe(
        await passes(harness),
      );
    },
    { timeout: 10_000, interval: 2 },
  );
}

/**
 * Returns when a pass begun after the watch heard a rewrite of the settings file
 * has ended. FSEvents can report the folder's own making after the watch starts,
 * but in order, so by then the watch has heard it and run its first pass.
 */
export async function settled(harness: BindingFolderHarness): Promise<void> {
  const { hooks } = harness.device;
  const heard = await hooks.reached("folder-file-changed");
  const settings = settingsFile(harness);
  writeFileSync(settings, readFileSync(settings));
  await vi.waitFor(
    async () => {
      expect(await hooks.reached("folder-file-changed")).toBeGreaterThan(heard);
    },
    { timeout: 30_000, interval: 10 },
  );
  const before = await passes(harness);
  await vi.waitFor(
    async () => {
      if ((await passes(harness)) === before) await folderTick(harness.device);
      expect(await passes(harness)).toBeGreaterThan(before);
      expect(await hooks.reached("folder-pass-ended")).toBe(
        await passes(harness),
      );
    },
    { timeout: 10_000, interval: 10 },
  );
}

/** Returns when the watch has begun no pass for half a second of real time, so a late file event or stream frame has been taken. */
export async function quiet(harness: BindingFolderHarness): Promise<void> {
  const { hooks } = harness.device;
  let last = await passes(harness);
  for (let still = 0; still < 5;) {
    await new Promise((resolve) => setTimeout(resolve, 100));
    const now = await passes(harness);
    const ended = await hooks.reached("folder-pass-ended");
    still = now === last && ended === now ? still + 1 : 0;
    last = now;
  }
}

/** Steps the clock, two seconds at a time, until neither a pass nor a file change has come, so a pass that a change heard earlier called for has run. */
export async function rested(harness: BindingFolderHarness): Promise<void> {
  for (let round = 0; round < 10; round++) {
    const [began, heard] = [await passes(harness), await changes(harness)];
    await seconds(harness, 2);
    await quiet(harness);
    if ((await passes(harness)) === began && (await changes(harness)) === heard)
      return;
  }
}
