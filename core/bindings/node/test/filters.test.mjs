// @ts-check
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { decodeFilter, encodeFilter, filterOperators } from "../index.js";

// The cases the server's parser and the core's model are both held to.
const SHARED = JSON.parse(
  readFileSync(
    new URL("../../../../conformance/fixtures/filter-expressions.json", import.meta.url),
    "utf8",
  ),
);

test("encodes and decodes every shared case in the fixture's JSON form", () => {
  for (const { description, text, expression } of SHARED.canonical) {
    assert.equal(encodeFilter(expression), text, description);
    assert.deepEqual(decodeFilter(text), expression, description);
  }
  for (const { description, text, canonical } of SHARED.variants) {
    assert.equal(encodeFilter(decodeFilter(text)), canonical, description);
  }
});

test("throws the server's code and message", () => {
  for (const { description, text, code, message } of SHARED.refused) {
    assert.throws(
      () => decodeFilter(text),
      {
        code: "validation",
        local: { code, details: null },
        message: `validation: (${code}) ${message}`,
      },
      description,
    );
  }
  assert.throws(
    () =>
      encodeFilter({
        join: "all",
        conditions: [
          { kind: "condition", field: { kind: "property", name: "a" }, operator: "eq" },
        ],
      }),
    { local: { code: "validation_error", details: null }, message: /takes a value/ },
  );
});

test("refuses a value that is not a model rather than guessing", () => {
  assert.throws(
    () =>
      encodeFilter(
        /** @type {any} */ ({ join: "both", conditions: [] }),
      ),
    /not a filter model/,
  );
});

test("offers the operators each field takes", () => {
  assert.deepEqual(filterOperators({ kind: "member", field: "emails", member: "address" }), ["eq", "in"]);
  assert.deepEqual(filterOperators({ kind: "tags" }), ["contains", "in", "exists", "not_exists"]);
});

test("builds a group and an in list and refuses a group inside a group", () => {
  const state = { kind: "system", name: "state" };
  const group = {
    kind: "group",
    join: "any",
    conditions: [
      { kind: "condition", field: state, operator: "in", value: ["active", "archived"] },
      { kind: "condition", field: { kind: "tags" }, operator: "contains", value: "x" },
    ],
  };
  const expression = {
    join: "all",
    conditions: [
      group,
      { kind: "condition", field: { kind: "property", name: "n" }, operator: "gt", value: 1 },
    ],
  };
  const text = '(state in ["active", "archived"] OR tags contains "x") AND properties.n gt 1';
  assert.equal(encodeFilter(expression), text);
  assert.deepEqual(decodeFilter(text), expression);
  assert.throws(
    () =>
      encodeFilter({
        join: "all",
        conditions: [{ kind: "group", join: "all", conditions: [group] }],
      }),
    { local: { code: "validation_error", details: null }, message: /cannot hold another group/ },
  );
  assert.throws(
    () =>
      encodeFilter({
        join: "all",
        conditions: [{ kind: "condition", field: state, operator: "in", value: "active" }],
      }),
    { local: { code: "validation_error", details: null } },
  );
});

test("a relative date crosses as its unit and offset", () => {
  const text = "properties.due_at in [today, this_week-1]";
  const expression = decodeFilter(text);
  assert.deepEqual(expression.conditions[0], {
    kind: "condition",
    field: { kind: "property", name: "due_at" },
    operator: "in",
    value: [
      { unit: "day", offset: 0 },
      { unit: "week", offset: -1 },
    ],
  });
  assert.equal(encodeFilter(expression), text);
});

test("names the device's zone only where it has an IANA name", () => {
  const binding = new URL("../index.js", import.meta.url).href;
  const script = `
    import { deviceZoneName } from ${JSON.stringify(binding)};
    console.log(JSON.stringify(deviceZoneName()));
  `;
  for (const [TZ, name] of [
    ["Asia/Kathmandu", "Asia/Kathmandu"],
    ["UTC0", "UTC"],
    ["EST5", null],
  ]) {
    const child = spawnSync(process.execPath, ["--input-type=module", "--eval", script], {
      env: { ...process.env, TZ },
      encoding: "utf8",
    });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(JSON.parse(child.stdout), name, TZ);
  }
});
