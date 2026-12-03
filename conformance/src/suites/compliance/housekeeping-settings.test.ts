import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  bootRefused,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  jobs,
  operatorOf,
  QUIET_SCHEDULE,
  runJob,
} from "../../utils/moved-clock.js";
import { listened, settingLines } from "../../utils/refused-boot.js";

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

const DAYS = [
  "MARFA_AUDIT_RETENTION_DAYS",
  "MARFA_TRASH_RETENTION_DAYS",
  "MARFA_EVENT_LOG_RETENTION_DAYS",
  "MARFA_INBOUND_HANDLED_RETENTION_DAYS",
  "MARFA_INBOUND_PENDING_RETENTION_DAYS",
  "MARFA_REVOKED_GRANT_RETENTION_DAYS",
  "MARFA_GRANT_INACTIVITY_DAYS",
] as const;
const HOURS = ["MARFA_UNAPPROVED_APP_RETENTION_HOURS"] as const;

const MAX_DAYS = 36_500;
const MAX_HOURS = 876_000;

const ALL = [...DAYS, ...HOURS];

const WIDEST: Record<string, string> = {
  ...Object.fromEntries(DAYS.map((name) => [name, String(MAX_DAYS)])),
  ...Object.fromEntries(HOURS.map((name) => [name, String(MAX_HOURS)])),
};

const OUTSIDE = (max: number): string[] => [
  String(max + 1),
  "-1",
  "1.5",
  "soon",
];

const RANGE: Record<string, string> = {
  ...Object.fromEntries(DAYS.map((name) => [name, "from 0 to 36500"])),
  ...Object.fromEntries(HOURS.map((name) => [name, "from 0 to 876000"])),
};

const LARGEST = (name: string): number =>
  (HOURS as readonly string[]).includes(name) ? MAX_HOURS : MAX_DAYS;

// Four boots, each with every setting outside its range, the way outside rotating so that each is refused for each way; one boot answers for all eight.
const refusals = new Map<string, string[]>();

beforeAll(async () => {
  for (let round = 0; round < 4; round += 1) {
    const env = Object.fromEntries(
      ALL.map((name, index) => [
        name,
        OUTSIDE(LARGEST(name))[(index + round) % 4]!,
      ]),
    );
    const refused = await bootRefused("retention-settings", { extraEnv: env });
    try {
      expect(refused).toMatchObject({ code: 1, signal: null });
      expect(listened(refused)).toBe(false);
      refusals.set(JSON.stringify(env), settingLines(refused));
    } finally {
      await refused.stop();
    }
  }
}, 8 * FRESH_SERVER_TIMEOUT_MS);

function expectRefused(names: readonly string[]): void {
  expect(refusals.size).toBe(4);
  for (const [given, lines] of refusals) {
    const env = JSON.parse(given) as Record<string, string>;
    for (const name of names) {
      const line = lines.find((l) => l.startsWith(`${name} `));
      expect(line, `${name} = ${env[name]}`).toBe(
        `${name} must be a whole number, ${RANGE[name]} (got "${env[name]}")`,
      );
    }
    expect(lines.map((l) => l.split(" ")[0]).sort()).toEqual([...ALL].sort());
  }
}

describe("a retention setting outside its range", () => {
  it("refuses a value of the day settings that is not a whole number from 0 through 36500, and names the setting", () => {
    expectRefused(DAYS);
  });

  it("refuses a value of the hour settings that is not a whole number from 0 through 876000, and names the setting", () => {
    expectRefused(HOURS);
  });
});

describe("a retention setting inside its range", () => {
  it(
    "starts with each setting empty, and with each at its smallest",
    async () => {
      // The witness for the refusals above: the settings are read, and the
      // ends of their ranges are not what is refused.
      for (const value of ["", "0"]) {
        const server = await bootFreshServer(
          "retention-settings-inside",
          Object.fromEntries(ALL.map((name) => [name, value])),
        );
        try {
          const listed = await operatorOf(server).listHousekeeping();
          expect(listed.status).toBe(200);
        } finally {
          await server.stop();
        }
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "finishes each cleanup job that reads a retention setting at the largest value with last_outcome succeeded",
    async () => {
      const server = await bootFreshServer("retention-settings-widest", {
        ...WIDEST,
        ...QUIET_SCHEDULE,
      });
      try {
        const readers = [
          "audit-cleanup",
          "trash-purge",
          "event-log-cleanup",
          "inbound-delivery-cleanup",
        ];
        const listed = await jobs(server);
        for (const name of readers) {
          expect(Object.keys(listed), name).toContain(name);
        }
        for (const name of readers) {
          const run = await runJob(server, name);
          expect(run.outcome, `${name}: ${String(run.error)}`).toBe(
            "succeeded",
          );
        }
        const after = await jobs(server);
        for (const name of readers) {
          expect(after[name]?.last_outcome, name).toBe("succeeded");
        }
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
