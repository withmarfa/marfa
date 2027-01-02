import { describe, expect, it } from "vitest";
import { distribution, scalar } from "./figures.js";
import { benchmarkEvent, captureUrl, propertyName } from "./posthog.js";
import type { FiguresFile } from "./report.js";
import type { Comparison } from "./slower.js";

const file: FiguresFile = {
  commit: "abc1234",
  runId: "42",
  date: "2026-11-03T04:43:00.000Z",
  profile: "scale-250k",
  host: "Example CPU 7763, 4 CPUs",
  items: 250_000,
  figures: [
    distribution(
      "get_item",
      "ms",
      Array.from({ length: 30 }, (_, i) => 10 + i),
    ),
    scalar("rss_at_rest", "MB", 400),
    scalar("bulk_page_ratio", "ratio", 1.1),
    scalar("seed_rate", "per_s", 330),
    scalar("items_seeded", "count", 250_000),
    scalar("server_restart", "ms", 1500),
    scalar("archive_export", "s", 120),
  ],
  missingSteps: [],
  problems: [],
};

describe("property names", () => {
  it("name a distribution's p50 and p95 with the unit", () => {
    expect(propertyName("get_item", "ms", "p95")).toBe("get_item_p95_ms");
    expect(propertyName("get_item", "ms", "p50")).toBe("get_item_p50_ms");
  });

  it("name a scalar with the unit", () => {
    expect(propertyName("rss_at_rest", "MB", "value")).toBe("rss_at_rest_mb");
    expect(propertyName("bulk_page_ratio", "ratio", "value")).toBe(
      "bulk_page_ratio_ratio",
    );
    expect(propertyName("seed_rate", "per_s", "value")).toBe("seed_rate_per_s");
    expect(propertyName("items_seeded", "count", "value")).toBe(
      "items_seeded_count",
    );
    expect(propertyName("archive_export", "s", "value")).toBe(
      "archive_export_s",
    );
  });
});

describe("the event", () => {
  const event = benchmarkEvent(file, {
    token: "phc_test",
    distinctId: "bench",
  });

  it("is one event with the token, a fixed id and no person profile", () => {
    expect(event.api_key).toBe("phc_test");
    expect(event.event).toBe("marfa nightly benchmark");
    expect(event.distinct_id).toBe("bench");
    expect(event.timestamp).toBe(file.date);
  });

  it("carries exactly these properties", () => {
    expect(Object.keys(event.properties).sort()).toEqual(
      [
        "$process_person_profile",
        "archive_export_s",
        "bulk_page_ratio_ratio",
        "commit",
        "failed_count",
        "get_item_p50_ms",
        "get_item_p95_ms",
        "items",
        "items_seeded_count",
        "passed",
        "processor",
        "profile",
        "rss_at_rest_mb",
        "run_id",
        "rerun",
        "rerun_count",
        "seed_rate_per_s",
        "server_restart_ms",
      ].sort(),
    );
  });

  it("holds numbers for figures and the verdict as given", () => {
    expect(event.properties).toMatchObject({
      get_item_p95_ms: 37.55,
      rss_at_rest_mb: 400,
      commit: "abc1234",
      run_id: "42",
      items: 250_000,
      passed: false,
      failed_count: 1,
      $process_person_profile: false,
    });
    for (const [key, value] of Object.entries(event.properties)) {
      if (key.endsWith("_ms") || key.endsWith("_mb"))
        expect(typeof value, key).toBe("number");
    }
  });

  it("counts a missing step as a failure", () => {
    const missing = benchmarkEvent(
      { ...file, figures: [], missingSteps: ["bulk", "export"] },
      { token: "t", distinctId: "d" },
    );
    expect(missing.properties).toMatchObject({
      passed: false,
      failed_count: 2,
    });
  });

  it("reports a clean night as passed", () => {
    const clean = benchmarkEvent(
      { ...file, figures: [scalar("rss_at_rest", "MB", 1)] },
      { token: "t", distinctId: "d" },
    );
    expect(clean.properties).toMatchObject({ passed: true, failed_count: 0 });
  });

  it("sends nothing for a figure that took no measurement, and still the verdict", () => {
    const unmeasured = benchmarkEvent(
      {
        ...file,
        figures: [
          distribution("get_item", "ms", []),
          scalar("rss_at_rest", "MB", Number.NaN),
          scalar("rss_peak", "MB", 120),
        ],
        missingSteps: ["bulk"],
      },
      { token: "t", distinctId: "d" },
    );
    expect(Object.keys(unmeasured.properties).sort()).toEqual(
      [
        "$process_person_profile",
        "commit",
        "failed_count",
        "items",
        "passed",
        "processor",
        "profile",
        "rss_peak_mb",
        "run_id",
        "rerun",
        "rerun_count",
      ].sort(),
    );
    expect(unmeasured.properties).toMatchObject({
      passed: false,
      failed_count: 3,
    });
  });

  it("leaves an unknown size out as null rather than zero", () => {
    const unknown = benchmarkEvent(
      { ...file, items: null },
      { token: "t", distinctId: "d" },
    );
    expect(unknown.properties.items).toBeNull();
  });
});

describe("the capture address", () => {
  it("joins the host and the capture path whatever slash the host ends with", () => {
    expect(captureUrl("https://eu.i.posthog.com")).toBe(
      "https://eu.i.posthog.com/i/v0/e/",
    );
    expect(captureUrl("https://eu.i.posthog.com/")).toBe(
      "https://eu.i.posthog.com/i/v0/e/",
    );
  });
});

describe("a night with a figure measured again", () => {
  const event = (met: boolean) =>
    benchmarkEvent(
      {
        ...file,
        figures: [
          {
            ...scalar("server_restart", "ms", met ? 290 : 5_000),
            firstRun: 4_000,
          },
        ],
      },
      { token: "t", distinctId: "d" },
    ).properties;

  it("names the figure and passes when the rerun met its ceiling", () => {
    expect(event(true)).toMatchObject({
      passed: true,
      rerun_count: 1,
      rerun: "server_restart",
      failed_count: 0,
    });
  });

  it("fails when the rerun missed too", () => {
    expect(event(false)).toMatchObject({
      passed: false,
      rerun_count: 1,
      failed_count: 1,
    });
  });
});

describe("what got slower", () => {
  const sent = (comparison: Comparison | null) =>
    benchmarkEvent(file, { token: "t", distinctId: "d" }, comparison)
      .properties;

  it("is counted and named, with the processor", () => {
    const slower = {
      figure: "folder_edit_cpu",
      unit: "s" as const,
      times: 1.29,
      since: "since November",
      tonight: 2.35,
      usual: 1.82,
    };
    expect(sent({ compared: 30, slower: [slower] })).toMatchObject({
      processor: "Example CPU 7763, 4 CPUs",
      slower_count: 1,
      slower: "folder_edit_cpu 1.29x since November",
    });
  });

  it("is a zero only when a comparison was made", () => {
    expect(sent({ compared: 30, slower: [] }).slower_count).toBe(0);
    expect(sent(null)).not.toHaveProperty("slower_count");
    expect(sent(null)).not.toHaveProperty("slower");
  });
});
