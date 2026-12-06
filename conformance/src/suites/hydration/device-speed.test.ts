// A measurement, not a service level: nothing here asserts a time. It compares builds of the `marfa` binary against one server, and runs only where `MARFA_DEVICE_SPEED_BINS` names them.
// `MARFA_DEVICE_SPEED_BINS` is a comma-separated list of `label=path`, release builds. `MARFA_DEVICE_SPEED_ROUNDS` (5) and `MARFA_DEVICE_SPEED_ITEMS` (3,000) size the run; `MARFA_DEVICE_SPEED_OUT` names a file for the JSON report.

import { cpSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { loadavg } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import { bootFreshServer } from "../../utils/fresh-server.js";
import { parseEnvFile } from "../../utils/target.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { bootServer, stopServer } from "../../../scripts/marfa-server.js";
import { percentile } from "../../utils/timing.js";

const SPEC = process.env.MARFA_DEVICE_SPEED_BINS ?? "";
const ROUNDS = Number(process.env.MARFA_DEVICE_SPEED_ROUNDS ?? "5");
const ITEMS = Number(process.env.MARFA_DEVICE_SPEED_ITEMS ?? "3000");
const BATCH = 250;
const TIER = "library" as const;

const builds = SPEC.split(",")
  .filter((part) => part.includes("="))
  .map((part) => {
    const [label, path] = part.split("=");
    return { label: label ?? "", path: path ?? "" };
  });

interface Measure {
  hydration_ms: number;
  write_drain_ms: number;
  recovery_ms: number;
  load_before: number;
  load_after: number;
}

const states: string[] = [];

afterAll(async () => {
  for (const state of states.splice(0)) {
    await stopServer({ state });
    rmSync(state, { recursive: true, force: true });
  }
}, 600_000);

function serverUrl(state: string): string {
  const url = parseEnvFile(
    readFileSync(join(state, "env"), "utf8"),
  ).MARFA_API_URL;
  if (!url) throw new Error("the boot wrote no address");
  return url;
}

/** Boots a server on its own copy of a backup, so each measurement starts from the same data. */
async function bootCopy(backup: string): Promise<string> {
  const state = tempFolder("sp-");
  cpSync(backup, state, { recursive: true });
  states.push(state);
  await bootServer({ state });
  return state;
}

async function stopCopy(state: string): Promise<void> {
  await stopServer({ state });
  states.splice(states.indexOf(state), 1);
  rmSync(state, { recursive: true, force: true });
}

function ms(start: number): number {
  return performance.now() - start;
}

describe.skipIf(builds.length < 2)(
  "a device's speed across builds of the binary",
  () => {
    it("times a hydration, a single write drained and a recovery run over the items held, in alternating rounds", async () => {
      const fresh = await bootFreshServer("device-speed");
      const client = new MarfaClient({
        baseUrl: fresh.apiUrl,
        apiKey: fresh.workingKey,
      });
      let firstId = "";
      for (let from = 0; from < ITEMS; from += BATCH) {
        const items = Array.from(
          { length: Math.min(BATCH, ITEMS - from) },
          (_, k) => ({
            type: "core.note",
            tier: TIER,
            properties: {
              title: `Note ${String(from + k)}`,
              body: "Some ordinary prose that a note carries, long enough to look like one. ".repeat(
                6,
              ),
            },
          }),
        );
        const written = await client.bulkItems({
          items,
          mode: "create_only",
          atomic: false,
        });
        expect(written.ok, JSON.stringify(written.error)).toBe(true);
        expect(written.data.counts.created).toBe(items.length);
        firstId ||= written.data.results[0]?.id ?? "";
      }
      expect(firstId).not.toBe("");
      const key = fresh.workingKey;
      const backup = await fresh.image();
      await fresh.stop();
      states.push(backup);

      const results = new Map<string, Measure[]>(
        builds.map((build) => [build.label, []]),
      );
      for (let round = 1; round <= ROUNDS; round += 1) {
        // Each round starts with another build, so none always runs first.
        const order = [...builds];
        if (round % 2 === 0) order.reverse();
        for (const build of order) {
          const loadBefore = loadavg()[0] ?? 0;
          const first = await bootCopy(backup);
          const device = new CliDevice({
            binary: build.path,
            store: newStore(`speed-${build.label}`),
            url: serverUrl(first),
            key,
          });
          let started = performance.now();
          const filled = await device.hydrate(["core.note"], TIER);
          expect(filled.ok, JSON.stringify(filled)).toBe(true);
          const hydration = ms(started);
          // The copy takes another writer's event, so a restored server's other event at that number expires it.
          const elsewhere = await new MarfaClient({
            baseUrl: serverUrl(first),
            apiKey: key,
          }).createItem({
            type: "core.note",
            tier: TIER,
            properties: { title: "written elsewhere" },
          });
          expect(elsewhere.ok, JSON.stringify(elsewhere.error)).toBe(true);
          const caughtUp = await device.catchUp();
          expect(caughtUp.ok, JSON.stringify(caughtUp)).toBe(true);
          const held = await device.get(firstId);
          expect(held.ok).toBe(true);
          if (!held.ok) return;
          const queued = await device.update(firstId, {
            properties: { title: `edited in round ${String(round)}` },
            version: held.value.version,
          });
          expect(queued.ok, JSON.stringify(queued)).toBe(true);
          started = performance.now();
          const drained = await device.drain();
          expect(drained.ok, JSON.stringify(drained)).toBe(true);
          const writeDrain = ms(started);
          await stopCopy(first);

          const second = await bootCopy(backup);
          const other = await new MarfaClient({
            baseUrl: serverUrl(second),
            apiKey: key,
          }).createItem({
            type: "core.note",
            tier: TIER,
            properties: { title: "written after the restore" },
          });
          expect(other.ok, JSON.stringify(other.error)).toBe(true);
          const recovered = device.reopen({ url: serverUrl(second) });
          const caught = await recovered.catchUp();
          expect(
            caught.ok ? "caught up" : caught.refusal.code,
            "the restored server did not expire the copy, so no recovery ran",
          ).toBe("copy_expired");
          started = performance.now();
          const refilled = await recovered.hydrate(["core.note"], TIER);
          expect(refilled.ok, JSON.stringify(refilled)).toBe(true);
          const recovery = ms(started);
          const listed = await recovered.list({});
          expect(listed.ok && listed.value.length).toBeGreaterThanOrEqual(
            ITEMS,
          );
          await stopCopy(second);

          results.get(build.label)?.push({
            hydration_ms: hydration,
            write_drain_ms: writeDrain,
            recovery_ms: recovery,
            load_before: loadBefore,
            load_after: loadavg()[0] ?? 0,
          });
        }
      }

      const report = Object.fromEntries(
        [...results].map(([label, runs]) => {
          const med = (pick: (run: Measure) => number) =>
            percentile(
              runs.map(pick).sort((a, b) => a - b),
              50,
            );
          return [
            label,
            {
              rounds: runs,
              median_hydration_ms: med((run) => run.hydration_ms),
              median_write_drain_ms: med((run) => run.write_drain_ms),
              median_recovery_ms: med((run) => run.recovery_ms),
            },
          ];
        }),
      );
      console.log(
        JSON.stringify({ items: ITEMS, rounds: ROUNDS, report }, null, 2),
      );
      const out = process.env.MARFA_DEVICE_SPEED_OUT;
      if (out)
        writeFileSync(
          out,
          JSON.stringify({ items: ITEMS, rounds: ROUNDS, report }, null, 2),
        );
    }, 3_600_000);
  },
);
