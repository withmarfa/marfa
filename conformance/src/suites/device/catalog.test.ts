import { DatabaseSync } from "node:sqlite";
import { describe, it, expect, afterEach } from "vitest";
import { startHarness, scriptHydration, type Harness } from "./harness.js";
import {
  wireType,
  edgeType,
  edgeTypeCatalog,
  copyHeldLog,
  copyLiveReplay,
  refusal,
  typeCatalog,
} from "../../device/marfa-answers.js";
import type {
  EdgeType,
  ItemType,
  Outcome,
  TypeField,
} from "../../device/protocol.js";

/**
 * "A working copy holds the catalog it reads its items by."
 *
 * An app shows an item by its type's fields and an edge by its type's names,
 * and a copy that can only answer that with the server reachable is a copy
 * that cannot show an item offline. So the copy keeps both catalogs, reads them
 * locally, says plainly when it has none, and lets a caller learn that they
 * changed.
 */

let harness: Harness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

/** A type an instance registered, as the listing answers it: declared, with
 *  no display hints of its own, so everything but its own fields is
 *  inherited. */
const RECIPE = {
  id: "acme.recipe",
  parent: "core.note",
  label: "Family recipe",
  version: 0,
  provenance: { origin: "registered", plugin: null, created_by: null },
  fields: {
    servings: {
      type: "number",
      description: "How many it feeds",
      required: true,
    },
    cuisine: { type: "string", enum_values: ["thai", "french"] },
  },
};

const MENTOR = edgeType("mentor-of", {
  label: "Mentees",
  reverse_label: "Mentor",
  cardinality: "one-to-many",
  from_type_constraints: ["core.note"],
  property_schema: { since: { type: "string", description: "When it began" } },
  reverse_name: "mentored-by",
  written_from: "to",
});

function value<T>(outcome: Outcome<T>, what: string): T {
  expect(outcome.ok, `${what}: ${JSON.stringify(outcome)}`).toBe(true);
  if (!outcome.ok) throw new Error(what);
  return outcome.value;
}

function byName(fields: TypeField[]): Record<string, TypeField> {
  return Object.fromEntries(fields.map((field) => [field.name, field]));
}

describe("The type catalog a working copy holds", () => {
  it("reads a registered type with its label and inherited fields, and an edge type's reverse name, from the copy alone", async () => {
    harness = await startHarness("catalog-offline");
    const { server, device } = harness;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog([RECIPE]),
      edgeTypes: edgeTypeCatalog([MENTOR]),
    });
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    const asked = server.requests.length;
    const local = device.reopen({ url: undefined, key: undefined });
    const types = value(await local.itemTypes(), "the list of item types");
    const recipe = value(await local.itemType("acme.recipe"), "acme.recipe");
    const edges = value(await local.edgeTypes(), "the list of edge types");
    const mentor = value(await local.edgeType("mentor-of"), "mentor-of");
    const parent = value(await local.edgeType("parent-of"), "parent-of");
    expect(
      server.requests.length,
      "a read of the catalog went to the server, so it answers nothing offline",
    ).toBe(asked);

    expect(
      types.map((type) => type.id).sort(),
      "the list does not hold the server's types, the registered one among them",
    ).toEqual(
      [
        "acme.recipe",
        "core.bookmark",
        "core.event",
        "core.file",
        "core.file.image",
        "core.file.webpage",
        "core.highlight",
        "core.note",
      ].sort(),
    );
    expect(
      types.find((type) => type.id === "acme.recipe"),
      "the list and the read by id answer the same type differently",
    ).toEqual(recipe);

    const recipeRead: Omit<ItemType, "fields"> = {
      id: "acme.recipe",
      label: "Family recipe",
      plural: "Family recipes",
      description: null,
      parent: "core.note",
      version: 0,
      tables: {},
      title_field: "title",
      body_field: "body",
      name_from_body: true,
      icon: "lucide:sticky-note",
      link_field: null,
      roles: [],
      feed_days: null,
      origin: "registered",
      plugin: null,
      creatable: true,
      revision: null,
    };
    const { fields, ...rest } = recipe;
    expect(
      rest,
      "the registered type did not reach the caller as the server holds it, its display hints inherited from its parent",
    ).toEqual(recipeRead);
    const named = byName(fields);
    expect(
      Object.keys(named).sort(),
      "the type's fields are not its own beside the ones it inherits",
    ).toEqual(["body", "cuisine", "language", "notes", "servings", "title"]);
    expect(named.servings).toEqual({
      name: "servings",
      type: "number",
      required: true,
      label: "Servings",
      description: "How many it feeds",
      declared_by: "acme.recipe",
      definition: { ...RECIPE.fields.servings, label: "Servings" },
    });
    expect(
      named.cuisine?.definition,
      "a field's definition did not reach the caller whole, with the label its name makes",
    ).toEqual({ ...RECIPE.fields.cuisine, label: "Cuisine" });
    expect(
      named.body,
      "an inherited field does not say which type declares it",
    ).toEqual({
      name: "body",
      type: "string",
      required: false,
      label: "Body",
      description: "The text of the note.",
      declared_by: "core.note",
      definition: {
        type: "string",
        label: "Body",
        description: "The text of the note.",
      },
    });

    expect(
      edges.map((type) => type.id).sort(),
      "the list does not hold the server's edge types, the registered one among them",
    ).toEqual(
      [
        "about",
        "attached-to",
        "comments-on",
        "derived-from",
        "excerpt-of",
        "in-collection",
        "in-folder",
        "in-thread",
        "mentor-of",
        "parent-of",
        "references",
        "supersedes",
      ].sort(),
    );
    const mentorRead: EdgeType = {
      id: "mentor-of",
      label: "Mentees",
      reverse_label: "Mentor",
      description: null,
      cardinality: "one-to-many",
      reverse_name: "mentored-by",
      written_from: "to",
      from_type_constraints: ["core.note"],
      to_type_constraints: ["*"],
      cascade_on_delete: "orphan",
      properties: [
        {
          name: "since",
          type: "string",
          required: false,
          label: "Since",
          description: "When it began",
          declared_by: "mentor-of",
          definition: { type: "string", description: "When it began" },
        },
      ],
      shipped: false,
      acyclic: false,
      flat: false,
    };
    expect(
      mentor,
      "the registered edge type, its reverse name and the end that writes it did not reach the caller unchanged",
    ).toEqual(mentorRead);
    expect(
      [parent.reverse_name, parent.written_from, parent.shipped],
      "a shipped edge type's reverse name did not reach the caller",
    ).toEqual(["child-of", "to", true]);
    const collected = edges.find((type) => type.id === "in-collection");
    expect(
      [parent.acyclic, parent.flat, collected?.acyclic, collected?.flat],
      "a shipped edge type's cycle and nesting rules did not reach the caller",
    ).toEqual([true, false, false, true]);
  });

  it("reads the tables a type declares and those it inherits, each labelled by its name where it declares none, from the copy alone", async () => {
    const ledger = wireType("acme.ledger", {
      tables: {
        lines: {
          columns: {
            due_at: { type: "date" },
            amount: { type: "number", adds_up: "sum", label: "Sum" },
          },
        },
      },
    });
    const yearly = wireType("acme.ledger.yearly", {
      parent: "acme.ledger",
      tables: {
        notes: {
          label: "Jottings",
          columns: { text: { type: "string", searchable: true } },
        },
      },
    });
    harness = await startHarness("catalog-tables");
    const { server, device } = harness;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog([ledger, yearly]),
      edgeTypes: edgeTypeCatalog([]),
    });
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    const local = device.reopen({ url: undefined, key: undefined });
    const own = value(await local.itemType("acme.ledger"), "acme.ledger");
    const below = value(
      await local.itemType("acme.ledger.yearly"),
      "acme.ledger.yearly",
    );
    const none = value(await local.itemType("core.note"), "core.note");
    const lines = {
      label: "Lines",
      columns: {
        due_at: { type: "date", label: "Due At" },
        amount: { type: "number", adds_up: "sum", label: "Sum" },
      },
    };
    expect(own.tables, "a type's own table did not reach the caller").toEqual({
      lines,
    });
    expect(
      below.tables,
      "a subtype did not read the table it inherits beside its own, each with its label",
    ).toEqual({
      lines,
      notes: {
        label: "Jottings",
        columns: { text: { type: "string", searchable: true, label: "Text" } },
      },
    });
    expect(
      none.tables,
      "a type that declares no table read as holding some",
    ).toEqual({});
    const listed = value(await local.itemTypes(), "the item types");
    expect(
      listed.find((type) => type.id === "acme.ledger.yearly"),
      "the list and the read by id answer a type's tables differently",
    ).toEqual(below);
  });

  it("reads a type's icon from the nearest type that sets it, from the copy alone", async () => {
    // The server lists each type's hints as declared, with the owner's icon
    // laid over the type it was chosen for (`types/icon-read`). A parent that
    // sets only a title and a child that sets only an icon both show.
    const stamp = wireType("acme.stamp", {
      parent: "core.note",
      icon: "lucide:stamp",
    });
    const stampedKid = wireType("acme.stamp.kid", { parent: "acme.stamp" });
    const loud = wireType("acme.stamp.loud", {
      parent: "acme.stamp",
      icon: "lucide:megaphone",
    });
    const bare = wireType("acme.bare");
    let ownerChose = false;
    harness = await startHarness("catalog-icon");
    const { server, device } = harness;
    const catalog = () =>
      typeCatalog([
        ownerChose
          ? {
              ...stamp,
              display_hints: {
                ...(stamp.display_hints as object),
                icon: "lucide:award",
              },
            }
          : stamp,
        stampedKid,
        loud,
        bare,
      ]);
    scriptHydration(server, {
      head: "1",
      catalog: catalog,
      edgeTypes: edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => catalog());
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    const local = device.reopen({ url: undefined, key: undefined });
    const icons = async () =>
      Object.fromEntries(
        await Promise.all(
          [
            "core.note",
            "acme.bare",
            "acme.stamp",
            "acme.stamp.kid",
            "acme.stamp.loud",
          ].map(
            async (id) =>
              [id, value(await local.itemType(id), id).icon] as const,
          ),
        ),
      );
    expect(
      await icons(),
      "a type's icon was not the nearest one set, or a type that sets none read as having none",
    ).toEqual({
      "core.note": "lucide:sticky-note",
      "acme.bare": null,
      "acme.stamp": "lucide:stamp",
      "acme.stamp.kid": "lucide:stamp",
      "acme.stamp.loud": "lucide:megaphone",
    });

    // A device that missed the change takes it with the next catch-up.
    ownerChose = true;
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const refreshed = device.reopen({ url: undefined, key: undefined });
    expect(
      [
        value(await refreshed.itemType("acme.stamp"), "acme.stamp").icon,
        value(await refreshed.itemType("acme.stamp.kid"), "acme.stamp.kid")
          .icon,
        value(await refreshed.itemType("acme.stamp.loud"), "acme.stamp.loud")
          .icon,
      ],
      "the owner's new icon did not reach the copy at its next catch-up, or did not reach the subtype that sets none",
    ).toEqual(["lucide:award", "lucide:award", "lucide:megaphone"]);
  });

  it("answers every catalog read on a copy that has never reached a server with the types Marfa ships", async () => {
    harness = await startHarness("catalog-never");
    const { server, device } = harness;
    // The state report makes the store without hydrating it (45).
    const status = value(await device.status(), "the state report");
    expect(status.hydration).toBe("never");
    expect(
      status.catalog_version,
      "a copy that has never read a server's catalog reports a version of one",
    ).toBeNull();

    const shipped = value(await device.itemTypes(), "the item types");
    expect(
      shipped.map((held) => held.id),
      "a copy with no server answered no types, which reads as an instance with none",
    ).toEqual(expect.arrayContaining(["core.note", "core.file"]));
    expect(value(await device.itemType("core.note"), "core.note").id).toBe(
      "core.note",
    );
    expect(value(await device.edgeTypes(), "the edge types")).not.toEqual([]);
    expect(value(await device.edgeType("parent-of"), "parent-of").shipped).toBe(
      true,
    );
    // A type nobody told the copy of is not one it knows.
    const absent = await device.itemType("acme.recipe");
    expect(absent.ok ? "answered" : absent.refusal.code).toBe("not_found");

    // The witness: a hydration replaces them with the server's.
    scriptHydration(server, { head: "1" });
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    expect(value(await device.itemTypes(), "the item types")).not.toEqual([]);
    expect(
      value(await device.status(), "the state report").catalog_version,
    ).not.toBeNull();
  });

  it("refuses a type the copy's catalog does not hold, naming it", async () => {
    harness = await startHarness("catalog-absent");
    const { server, device } = harness;
    scriptHydration(server, { head: "1" });
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    value(await device.itemType("core.note"), "the witness, core.note");
    const absent = await device.itemType("acme.absent");
    expect(absent.ok ? "answered" : absent.refusal.code).toBe("not_found");
    expect(absent.ok ? "" : absent.refusal.raw).toContain("acme.absent");
    const absentEdge = await device.edgeType("absent-of");
    expect(absentEdge.ok ? "answered" : absentEdge.refusal.code).toBe(
      "not_found",
    );
    expect(absentEdge.ok ? "" : absentEdge.refusal.raw).toContain("absent-of");
  });

  it("moves the catalog version when a catch-up reads a changed catalog, and only then", async () => {
    harness = await startHarness("catalog-version");
    const { server, device } = harness;
    let registered = false;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog(),
      edgeTypes: () => edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const hydrated = value(await device.status(), "the state report");
    expect(
      typeof hydrated.catalog_version,
      "a hydrated copy reports no catalog version",
    ).toBe("number");

    value(await device.catchUp(), "a catch-up against the same catalog");
    expect(
      value(await device.status(), "the state report").catalog_version,
      "a refresh that changed nothing moved the version, so a caller would read the catalog again for nothing",
    ).toBe(hydrated.catalog_version);

    registered = true;
    value(await device.catchUp(), "a catch-up against a changed catalog");
    const changed = value(await device.status(), "the state report");
    expect(
      changed.catalog_version,
      "a refresh that changed the catalog left the version where it was, so a caller is never told",
    ).not.toBe(hydrated.catalog_version);
    expect(
      value(await device.itemType("acme.recipe"), "acme.recipe").label,
    ).toBe("Family recipe");
    expect(
      value(await device.edgeType("mentor-of"), "mentor-of").reverse_name,
    ).toBe("mentored-by");
  });

  it("moves the catalog version when only a type's feed window changes, and answers the window from the copy alone", async () => {
    harness = await startHarness("catalog-feed-window");
    const { server, device } = harness;
    let window: Record<string, unknown> = { feed_days: 30 };
    const types = () =>
      typeCatalog([
        wireType("acme.base", { retentionPolicy: window }),
        wireType("acme.child", { parent: "acme.base" }),
      ]);
    scriptHydration(server, {
      head: "1",
      catalog: types(),
      edgeTypes: () => edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => types());
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const held = value(await device.status(), "the state report");
    expect(
      value(await device.itemType("acme.child"), "acme.child").feed_days,
      "a child did not take the window its parent names",
    ).toBe(30);

    window = { feed_days: 7 };
    value(await device.catchUp(), "a catch-up against a changed window");
    const moved = value(await device.status(), "the state report");
    expect(
      moved.catalog_version,
      "a changed feed window left the catalog version where it was",
    ).not.toBe(held.catalog_version);
    expect(
      value(await device.itemType("acme.child"), "acme.child").feed_days,
    ).toBe(7);

    window = { feed_days: null };
    value(await device.catchUp(), "a catch-up against a window set to null");
    expect(
      value(await device.status(), "the state report").catalog_version,
      "a window changed to null left the catalog version where it was",
    ).not.toBe(moved.catalog_version);
    expect(
      value(await device.itemType("acme.child"), "acme.child").feed_days,
    ).toBeNull();
  });

  it("answers each type's origin and plugin from the copy alone, and moves the catalog version when a refresh changes provenance", async () => {
    harness = await startHarness("catalog-provenance");
    const { server, device } = harness;
    let provenance: Record<string, unknown> | undefined = undefined;
    const types = () =>
      typeCatalog([
        wireType("acme.own"),
        wireType(
          "acme.plugged",
          provenance === undefined ? {} : { provenance },
        ),
        wireType("acme.odd", { provenance: { origin: "from-the-future" } }),
        wireType("acme.silent", { provenance: {} }),
        wireType("acme.nameless", { provenance: { origin: "plugin" } }),
        wireType("acme.unnamed", {
          provenance: { origin: "plugin", plugin: { version: "1.0.0" } },
        }),
        wireType("acme.unversioned", {
          provenance: { origin: "plugin", plugin: { name: "tickets" } },
        }),
      ]);
    scriptHydration(server, {
      head: "1",
      catalog: types(),
      edgeTypes: () => edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => types());
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const read = async (id: string) => value(await device.itemType(id), id);
    const held = value(await device.status(), "the state report");
    expect(await read("core.note")).toMatchObject({
      origin: "platform",
      plugin: null,
    });
    expect(await read("acme.own")).toMatchObject({
      origin: "registered",
      plugin: null,
    });
    expect(
      await read("acme.odd"),
      "an origin the copy does not know was not read as unknown",
    ).toMatchObject({ origin: "unknown", plugin: null });
    expect(
      await read("acme.silent"),
      "a type naming no origin was not read as unknown",
    ).toMatchObject({ origin: "unknown", plugin: null });
    for (const id of ["acme.nameless", "acme.unnamed", "acme.unversioned"]) {
      expect(
        await read(id),
        `${id} named a plugin origin without both a plugin name and version and was not read as unknown`,
      ).toMatchObject({ origin: "unknown", plugin: null });
    }

    const steps: Array<Record<string, unknown> | undefined> = [
      {
        origin: "plugin",
        plugin: { name: "tickets", version: "1.0.0" },
        created_by: null,
      },
      {
        origin: "plugin",
        plugin: { name: "tickets", version: "1.1.0" },
        created_by: null,
      },
      undefined,
    ];
    let before = held.catalog_version;
    for (const step of steps) {
      provenance = step;
      value(await device.catchUp(), "a catch-up against a changed plugin");
      const now = value(await device.status(), "the state report");
      expect(
        now.catalog_version,
        "a plugin changing the type's provenance left the catalog version where it was",
      ).not.toBe(before);
      before = now.catalog_version;
      expect(await read("acme.plugged")).toMatchObject(
        step === undefined
          ? { origin: "registered", plugin: null }
          : { origin: "plugin", plugin: step.plugin },
      );
    }
  });

  it("answers whether a person can create each type from the copy alone, and moves the catalog version when a refresh changes it", async () => {
    harness = await startHarness("catalog-creatable");
    const { server, device } = harness;
    let creatable = false;
    // A catalog that says nothing, and hidden types a catalog calls creatable.
    const { creatable: _silent, ...silent } = wireType("acme.silent");
    const types = () =>
      typeCatalog([
        wireType("acme.fed", { creatable }),
        silent,
        wireType("system.odd", { creatable: true }),
        wireType("app.odd.state", { creatable: true }),
      ]);
    scriptHydration(server, {
      head: "1",
      catalog: types(),
      edgeTypes: () => edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => types());
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const local = device.reopen({ url: undefined, key: undefined });
    const read = async (id: string) =>
      value(await local.itemType(id), id).creatable;
    expect(await read("acme.fed")).toBe(false);
    expect(await read("acme.silent")).toBe(true);
    expect(await read("system.odd")).toBe(false);
    expect(await read("app.odd.state")).toBe(false);

    const held = value(await device.status(), "the state report");
    creatable = true;
    value(await device.catchUp(), "a catch-up against a changed catalog");
    expect(
      value(await device.status(), "the state report").catalog_version,
    ).not.toBe(held.catalog_version);
    expect(value(await device.itemType("acme.fed"), "acme.fed").creatable).toBe(
      true,
    );
  });

  it("answers each type's revision as the server last answered it, and moves it and the catalog version when a refresh changes the type", async () => {
    harness = await startHarness("catalog-revision");
    const { server, device } = harness;
    let revision = "r1";
    const types = () =>
      typeCatalog([
        wireType("acme.own", { revision }),
        wireType("acme.child", { parent: "acme.own", revision: "child-1" }),
        wireType("acme.silent"),
      ]);
    scriptHydration(server, {
      head: "1",
      catalog: types(),
      edgeTypes: () => edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => types());
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const read = async (id: string) =>
      value(await device.itemType(id), id).revision;
    expect(await read("acme.own")).toBe("r1");
    expect(
      await read("acme.child"),
      "a child took its parent's revision, or lost its own",
    ).toBe("child-1");
    expect(await read("acme.silent")).toBeNull();
    expect(await read("core.note")).toBeNull();

    const held = value(await device.status(), "the state report");
    value(await device.catchUp(), "a catch-up against the same catalog");
    expect(
      value(await device.status(), "the state report").catalog_version,
    ).toBe(held.catalog_version);

    revision = "r2";
    value(await device.catchUp(), "a catch-up against a changed type");
    expect(
      await read("acme.own"),
      "the copy kept the revision it first held",
    ).toBe("r2");
    expect(
      value(await device.status(), "the state report").catalog_version,
      "a changed revision left the catalog version where it was",
    ).not.toBe(held.catalog_version);
  });

  it("keeps the catalog version where it was when a copy that held a type's creator catches up against the same catalog", async () => {
    harness = await startHarness("catalog-creator");
    const { server, device } = harness;
    const types = () => typeCatalog([wireType("acme.own")]);
    scriptHydration(server, {
      head: "1",
      catalog: types(),
      edgeTypes: () => edgeTypeCatalog([]),
    });
    server.copyAnswer("GET", "/types", () => types());
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const held = value(await device.status(), "the state report");
    // A copy made before the device left the creator out holds it in every row.
    const store = new DatabaseSync(device.store);
    try {
      store.exec(
        `UPDATE types SET json = json_set(json, '$.provenance.created_by',
           json('{"kind":"key","id":"fixture-key"}'))
         WHERE id = 'acme.own'`,
      );
    } finally {
      store.close();
    }
    value(await device.catchUp(), "a catch-up against the same catalog");
    const now = value(await device.status(), "the state report");
    expect(
      now.catalog_version,
      "a creator the copy never answers moved the catalog version",
    ).toBe(held.catalog_version);
  });

  it("keeps the catalogs and the version it held when a refresh fails after the item types", async () => {
    harness = await startHarness("catalog-part-way");
    const { server, device } = harness;
    let registered = false;
    let edgeTypesFail = false;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog(),
      edgeTypes: () =>
        edgeTypesFail
          ? refusal(500, "internal_error", "The edge types could not be read")
          : edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const held = value(await device.status(), "the state report");

    // The item types are answered, changed, and the edge types after them
    // are not.
    registered = true;
    edgeTypesFail = true;
    const failed = await device.catchUp();
    expect(failed.ok, JSON.stringify(failed)).toBe(false);
    expect(
      value(await device.status(), "the state report").catalog_version,
    ).toBe(held.catalog_version);
    expect(
      (await device.itemType("acme.recipe")).ok,
      "the copy took the item types of a refresh that failed",
    ).toBe(false);

    // The witness: the same refresh, answered whole, is taken.
    edgeTypesFail = false;
    value(await device.catchUp(), "a catch-up against the changed catalog");
    expect(
      value(await device.status(), "the state report").catalog_version,
    ).not.toBe(held.catalog_version);
    expect(
      value(await device.itemType("acme.recipe"), "acme.recipe").label,
    ).toBe("Family recipe");
  });

  it("says in a catch-up's report whether it changed the catalog", async () => {
    harness = await startHarness("catalog-report");
    const { server, device } = harness;
    let registered = false;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog(),
      edgeTypes: () => edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    server.copyAnswer("GET", "/events", copyLiveReplay("1", []));
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    const unchanged = value(
      await device.catchUp(),
      "a catch-up against the same catalog",
    );
    expect(
      unchanged.catalog_changed,
      "a catch-up that read the catalog the copy holds said it changed",
    ).toBe(false);

    registered = true;
    const changed = value(
      await device.catchUp(),
      "a catch-up against a changed catalog",
    );
    expect(
      changed.catalog_changed,
      "a catch-up that changed the catalog did not say so",
    ).toBe(true);
  });

  it("says a failed catch-up changed the catalog before it failed", async () => {
    harness = await startHarness("catalog-failed-catch-up");
    const { server, device } = harness;
    let registered = false;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog(),
      edgeTypes: () => edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    // The stream fails after the catalog is read, so the catch-up fails
    // with the catalog already taken.
    server.copyAnswer(
      "GET",
      "/events",
      refusal(500, "internal_error", "The event stream could not be opened"),
    );
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    const held = value(await device.status(), "the state report");
    const told = async (what: string) => {
      const failed = await device.catchUp();
      expect(failed.ok, `${what}: ${JSON.stringify(failed)}`).toBe(false);
      if (failed.ok) throw new Error(what);
      expect(failed.refusal.code).toBe("server");
      return (JSON.parse(failed.refusal.raw) as { catalog_changed?: unknown })
        .catalog_changed;
    };

    // The witness: the same failure against the catalog the copy holds.
    expect(
      await told("a failed catch-up against the same catalog"),
      "a failed catch-up that read the catalog the copy holds said it changed",
    ).toBe(false);

    registered = true;
    expect(
      await told("a failed catch-up against a changed catalog"),
      "a catch-up that changed the catalog and then failed did not say the catalog changed",
    ).toBe(true);
    expect(
      value(await device.status(), "the state report").catalog_version,
      "the catch-up that failed did not keep the catalog it changed",
    ).not.toBe(held.catalog_version);
  });

  it("tells a held stream's caller when it reads a changed catalog", async () => {
    harness = await startHarness("catalog-follow");
    const { server, device } = harness;
    let registered = false;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog(),
      edgeTypes: () => edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    server.copyAnswer("GET", "/events", copyHeldLog([]));
    value(await device.hydrate(["core.note"], "library"), "the hydration");

    // The witness: a stream that reads the catalog the copy holds says nothing.
    const unchanged = value(await device.follow(2), "a follow");
    expect(
      unchanged.changes,
      "a held stream announced a catalog that had not changed",
    ).toEqual([]);

    registered = true;
    const followed = value(await device.follow(2), "a follow");
    expect(
      followed.changes.map(({ event, item_id, edge_id }) => ({
        event,
        item_id,
        edge_id,
      })),
      "a held stream read a changed catalog and did not tell its caller",
    ).toEqual([{ event: "catalog.changed", item_id: null, edge_id: null }]);
    expect(
      followed.changes.map((change) => change.cursor),
      "the change did not name the cursor the stream holds",
    ).toEqual(["1"]);
    expect(
      value(await device.edgeType("mentor-of"), "mentor-of").reverse_name,
    ).toBe("mentored-by");
  });

  it("replaces a server's catalog it holds with the one the next hydration reads", async () => {
    harness = await startHarness("catalog-rehydrate");
    const { server, device } = harness;
    let registered = true;
    scriptHydration(server, {
      head: "1",
      catalog: typeCatalog([RECIPE]),
      edgeTypes: () => edgeTypeCatalog(registered ? [MENTOR] : []),
    });
    server.copyAnswer("GET", "/types", () =>
      typeCatalog(registered ? [RECIPE] : []),
    );
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    // The witness: the first hydration holds the registered types.
    value(await device.itemType("acme.recipe"), "acme.recipe");
    value(await device.edgeType("mentor-of"), "mentor-of");

    registered = false;
    value(await device.hydrate(["core.note"], "library"), "the hydration");
    for (const read of [
      await device.itemType("acme.recipe"),
      await device.edgeType("mentor-of"),
    ]) {
      expect(
        read.ok,
        "a hydration kept a type the server's catalog no longer holds",
      ).toBe(false);
      if (!read.ok) expect(read.refusal.code).toBe("not_found");
    }
  });
});
