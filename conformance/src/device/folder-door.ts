import { v7 as uuidv7 } from "uuid";
import {
  answers,
  SCRIPTED_TYPES,
  refusal,
  wireEdge,
  wireItem,
  type ConflictSnapshotBody,
} from "./marfa-answers.js";
import type { Answer } from "./scripted-server.js";

/** `core.note`'s policy, which the server answers a collision with
 *  (`versions/stale-merge-policy`). The door's items are notes and files, and
 *  a file's properties collide under the same default. */
const NOTE_MERGE_POLICY = {
  fields: { body: "keep_both_copies", notes: "keep_both_copies" },
  default: "last_writer_wins",
};

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** An item the scripted door holds, as the real server would keep it. */
export interface DoorItem {
  properties: Record<string, unknown>;
  source?: string;
  source_id: string | null;
  type?: string;
  version: number;
  /** An item somebody trashed, which a natural key still resolves. */
  trashed?: boolean;
  /** The item's tags, which a read answers in its metadata. */
  tags?: string[];
  tier?: "library" | "feed";
  /** The item's own time as the server stores it, UTC at millisecond
   *  precision, where a write named one (`items/occurred-at-utc`); unset, it
   *  is the item's `created_at` (`items/occurred-at-default`). */
  occurred_at?: string;
  /** `archived`, where a transition moved it there. */
  state?: string;
  /** A conflicted copy's `derived-from` edge to its original (`versions/copy-link`). */
  derivedFrom?: { id: string; target: string };
}

/** The tag the server gives the sibling a keep-both resolution writes. */
export const CONFLICTED_COPY_TAG = "conflicted-copy";

/** A create's body, as far as the door reads it. */
export interface DoorCreate {
  id?: string;
  type?: string;
  properties: Record<string, unknown>;
  source?: string;
  source_id?: string;
  tier?: "library" | "feed";
  occurred_at?: string;
  version?: number;
}

/** A time as the server stores it (`items/occurred-at-utc`): an RFC 3339 date-time, at millisecond precision. */
export function storedTime(sent: string): string {
  return new Date(sent).toISOString();
}

/** What an item's `created_at` is where a write names its own time. */
const CREATED_AT = "2026-09-18T00:00:00.000Z";

/** What the door decided, beside the answer it gives. */
export interface DoorDecision {
  answer: Answer;
  /** The item the create made, where it made one. */
  minted?: string;
}

/**
 * The item doors a folder's drain reaches, deciding as the real server does
 * (`items/natural-key-upsert`, `items/natural-key-id-mismatch` and
 * `items/source-unclaimed`; `versions/create-order`).
 *
 * A folder fixture scripts its server with this rather than with fixed
 * answers, because what a folder does depends on what the server decides:
 * whether a create lands on an item or makes one, is refused for an id or a
 * version, or is refused a source the key does not claim; whether an update
 * lands, names an item that is not there or one in the bin; whether a read finds
 * the item. The queue's fixtures for an edit behind an edit use it for the same
 * reason: what the second edit meets depends on what the server made of the
 * first. `fidelity.test.ts` holds each of those decisions to the real
 * server's for the same request, so a fixture passing against this door is
 * passing against the server's rules and not against this file's.
 */
export class FolderDoor {
  /** Every item the door holds by id, including the ones it was seeded with. */
  readonly rows = new Map<string, DoorItem>();

  /** The properties each item held at each version it has moved past: the
   *  snapshots the server keeps and merges a stale write against. */
  private readonly snapshots = new Map<string, Map<number, DoorItem>>();

  constructor(
    seeded: Iterable<[string, DoorItem]> = [],
    /** Whether the credential's key claims a source other than its own. */
    readonly claims: (source: string) => boolean = () => true,
    /** Whether the credential may read a type, which decides what a
     *  natural key resolving an item of it may learn
     *  (`items/natural-key-unreadable`). */
    readonly reads: (type: string) => boolean = () => true,
    /** Whether the refusal for such an item names its id and type, which the
     *  real server never does. A fixture asserting a folder learns nothing
     *  of the item sets this for its control, to show that what the refusal
     *  carries does reach what it asserts on. */
    readonly names: boolean = false,
    /** The field the items' type names as its `link_field`, which a
     *  keep-both copy never holds (`items/link-keep-both`). */
    readonly linkField: string | null = null,
  ) {
    for (const [id, row] of seeded) this.rows.set(id, row);
  }

  private properties(
    typeId: string | undefined,
    properties: Record<string, unknown>,
    update = false,
  ): Record<string, unknown> {
    const type = SCRIPTED_TYPES.find(
      (type) => type.id === (typeId ?? "core.note"),
    );
    const fields = type?.fields as
      Record<string, { required?: boolean }> | undefined;
    return fields === undefined
      ? properties
      : Object.fromEntries(
          Object.entries(properties).filter(
            ([name, value]) =>
              value !== null ||
              (!update && !Object.hasOwn(fields, name)) ||
              fields[name]?.required === true,
          ),
        );
  }

  private store(id: string, row: DoorItem): void {
    this.rows.set(id, {
      ...row,
      properties: this.properties(row.type, row.properties),
    });
  }

  /** The item a natural key names, if the door holds one. */
  keyed(source: string | undefined, sourceId: string): string | undefined {
    return [...this.rows].find(
      ([, row]) => row.source === source && row.source_id === sourceId,
    )?.[0];
  }

  create(sent: DoorCreate): DoorDecision {
    sent = { ...sent, properties: this.properties(sent.type, sent.properties) };
    if (sent.source !== undefined && !this.claims(sent.source)) {
      return {
        answer: refusal(
          403,
          "forbidden",
          `This credential may not write under the source "${sent.source}". A write names its own credential's source, one that credential claims, or an import source.`,
          { source: sent.source },
        ),
      };
    }
    const incumbent =
      sent.source_id === undefined
        ? undefined
        : this.keyed(sent.source, sent.source_id);
    // An id the door already holds, where no natural key resolves an item, is a
    // repeat of a create it performed: acknowledged with the item as it stands,
    // and nothing written (`items/create-repeat` and
    // `items/create-repeat-silent`). A repeat naming an item of another type is
    // refused `id_reused`, which the door does not model.
    const repeated = sent.id === undefined ? undefined : this.rows.get(sent.id);
    if (
      incumbent === undefined &&
      sent.id !== undefined &&
      repeated !== undefined
    ) {
      if ((repeated.type ?? "core.note") !== (sent.type ?? "core.note")) {
        return {
          answer: refusal(
            501,
            "not_scripted",
            "the scripted folder door does not refuse an id reused for another type",
          ),
        };
      }
      return { answer: this.acknowledged(sent.id) };
    }
    if (incumbent !== undefined) {
      const held = this.rows.get(incumbent)!;
      sent = {
        ...sent,
        properties: this.properties(held.type, sent.properties, true),
      };
      // Asked before anything else about the item, and answered without
      // naming it: the key learns its key is taken and nothing more.
      if (!this.reads(held.type ?? "core.note")) {
        return {
          answer: refusal(
            403,
            "type_not_permitted",
            "The natural key resolves an item of a type this credential may not reach",
            this.names
              ? { id: incumbent, type: held.type ?? "core.note" }
              : undefined,
          ),
        };
      }
      // An item in the bin is acknowledged and not written, whatever version
      // the create carries (`versions/create-trashed-version`).
      if (held.trashed === true) {
        return { answer: this.acknowledged(incumbent) };
      }
      if (sent.id !== undefined && sent.id !== incumbent) {
        return {
          answer: answers.idNotTheKeys(
            sent.id,
            incumbent,
            sent.source ?? "",
            sent.source_id ?? "",
          ),
        };
      }
      // A version makes the upsert conditional. A version the item has moved
      // past is merged against its snapshot, and one no snapshot covers is
      // refused: zero, which the server never mints, among them
      // (`versions/create-ancestor-none`).
      const ancestor =
        sent.version === undefined
          ? undefined
          : this.snapshots.get(incumbent)?.get(sent.version);
      if (ancestor !== undefined) {
        const colliding = Object.keys(sent.properties)
          .filter(
            (field) =>
              !same(sent.properties[field], ancestor.properties[field]) &&
              !same(held.properties[field], ancestor.properties[field]),
          )
          .sort();
        // A stale create whose changes collide with nothing is merged over
        // the item as it stands: only what it changed since the version it
        // names is applied, and the answer is the upsert's.
        if (colliding.length === 0) {
          const changed = Object.fromEntries(
            Object.entries(sent.properties).filter(
              ([field, value]) => !same(value, ancestor.properties[field]),
            ),
          );
          const merged = { ...held.properties, ...changed };
          if (this.holds(held.properties, merged)) {
            return { answer: this.acknowledged(incumbent) };
          }
          this.remember(incumbent, held);
          this.store(incumbent, {
            ...held,
            properties: merged,
            version: held.version + 1,
          });
          return { answer: answers.upserted(this.wire(incumbent)) };
        }
        return {
          answer: answers.versionConflict(
            this.snapshot(incumbent, held),
            this.snapshot(incumbent, ancestor),
            colliding,
            NOTE_MERGE_POLICY,
          ),
        };
      }
      if (sent.version !== undefined && sent.version !== held.version) {
        return {
          answer: answers.ancestorUnavailable(
            this.snapshot(incumbent, held),
            sent.version,
          ),
        };
      }
      const now: DoorItem = {
        ...held,
        properties: { ...held.properties, ...sent.properties },
        version: held.version + 1,
      };
      if (this.holds(held.properties, now.properties)) {
        return { answer: this.acknowledged(incumbent) };
      }
      this.remember(incumbent, held);
      this.store(incumbent, now);
      return { answer: answers.upserted(this.wire(incumbent)) };
    }
    const id = sent.id ?? uuidv7();
    this.store(id, {
      properties: sent.properties,
      source: sent.source,
      source_id: sent.source_id ?? null,
      type: sent.type,
      ...(sent.tier === undefined ? {} : { tier: sent.tier }),
      ...(sent.occurred_at === undefined
        ? {}
        : { occurred_at: storedTime(sent.occurred_at) }),
      version: 1,
    });
    return { answer: answers.created(this.wire(id)), minted: id };
  }

  /**
   * An update, which moves none of type, source or key unless it names the
   * key. On the version the item is at it lands. On one the item has moved
   * past it is merged against that version's snapshot as the server merges
   * it (`versions/merge-stale`, `versions/stale-collision`,
   * `versions/auto-resolved` and `versions/copy-written`): a property, or
   * the natural key, that only it changed is applied, one both changed
   * collides, and a collision is refused where the caller did not ask the
   * server to resolve. Where it did, a last-writer property and the natural
   * key take this write's value, and a keep-both property keeps the item's
   * while this write's goes to a sibling:
   * the item's properties with the losing values laid over, under the item's
   * type and source and no natural key, tagged as a conflicted copy.
   */
  update(
    id: string,
    sent: {
      properties?: Record<string, unknown>;
      properties_mode?: "merge" | "replace";
      source_id?: string;
      type?: string;
      retype?: boolean;
      tier?: "library" | "feed";
      occurred_at?: string;
      version: number;
      version_match?: "exact";
    },
    options: { resolve?: boolean } = {},
  ): Answer {
    // An item in the bin, or of a type the key cannot read, is not there to an
    // update, as it is not to a read (`keys-and-oauth/unreadable-as-missing`).
    const before = this.rows.get(id);
    if (!this.shows(before)) {
      return answers.itemNotFound();
    }
    const sentProperties = this.properties(
      sent.type ?? before.type,
      sent.properties ?? {},
      true,
    );
    // Under replace the body is the item's whole properties, so a field it
    // leaves out is one it clears (`items/update-replace`).
    const replace = sent.properties_mode === "replace";
    const moves = {
      ...(sent.retype === true && sent.type !== undefined
        ? { type: sent.type }
        : {}),
      ...(sent.tier === undefined ? {} : { tier: sent.tier }),
      ...(sent.occurred_at === undefined
        ? {}
        : { occurred_at: storedTime(sent.occurred_at) }),
    };
    let applied: Record<string, unknown> = sentProperties;
    let cleared: string[] = replace
      ? Object.keys(before.properties).filter(
          (field) => !(field in sentProperties),
        )
      : [];
    let sourceId = sent.source_id ?? before.source_id;
    let resolution: Record<string, string> | undefined;
    let sibling: string | undefined;
    // Exact is refused once the item moved on, conflict mode or not
    // (`versions/exact-match`).
    if (sent.version_match === "exact" && sent.version !== before.version) {
      return answers.staleVersion(this.snapshot(id, before), sent.version);
    }
    if (sent.version !== before.version) {
      const ancestor = this.snapshots.get(id)?.get(sent.version);
      if (ancestor === undefined) {
        return answers.ancestorUnavailable(
          this.snapshot(id, before),
          sent.version,
        );
      }
      const fields = replace
        ? [
            ...new Set([
              ...Object.keys(sentProperties),
              ...Object.keys(ancestor.properties),
            ]),
          ]
        : Object.keys(sentProperties);
      const sides = fields.map((field) => ({
        field,
        mine: sentProperties[field],
        base: ancestor.properties[field],
        theirs: before.properties[field],
      }));
      if (sent.source_id !== undefined) {
        sides.push({
          field: "source_id",
          mine: sent.source_id,
          base: ancestor.source_id,
          theirs: before.source_id,
        });
      }
      const changed = sides.filter((side) => !same(side.mine, side.base));
      // Both changed it, whether or not to the same value: the server calls
      // that a collision too, and resolves it to the value both wrote.
      const colliding = changed.filter((side) => !same(side.theirs, side.base));
      if (colliding.length > 0 && options.resolve !== true) {
        return answers.versionConflict(
          this.snapshot(id, before),
          this.snapshot(id, ancestor),
          colliding.map((side) => side.field).sort(),
          NOTE_MERGE_POLICY,
        );
      }
      const keepBoth = Object.keys(NOTE_MERGE_POLICY.fields);
      const kept = colliding.filter((side) => keepBoth.includes(side.field));
      const taken = changed.filter(
        (side) => side.field !== "source_id" && !kept.includes(side),
      );
      applied = Object.fromEntries(
        taken
          .filter((side) => side.mine !== undefined)
          .map((side) => [side.field, side.mine]),
      );
      cleared = taken
        .filter((side) => side.mine === undefined)
        .map((side) => side.field);
      sourceId = changed.some((side) => side.field === "source_id")
        ? (sent.source_id ?? before.source_id)
        : before.source_id;
      if (colliding.length > 0) {
        resolution = Object.fromEntries(
          colliding.map((side) => [
            side.field,
            kept.includes(side) ? "keep_both_copies" : "last_writer_wins",
          ]),
        );
      }
      if (kept.length > 0) {
        sibling = uuidv7();
        const copied: Record<string, unknown> = {
          ...before.properties,
          ...Object.fromEntries(kept.map((side) => [side.field, side.mine])),
        };
        if (this.linkField !== null) delete copied[this.linkField];
        this.store(sibling, {
          properties: copied,
          source: before.source,
          source_id: null,
          type: before.type,
          version: 1,
          tags: [...new Set([...(before.tags ?? []), CONFLICTED_COPY_TAG])],
          derivedFrom: { id: uuidv7(), target: id },
        });
      }
    }
    const properties = { ...before.properties, ...applied };
    for (const field of cleared) delete properties[field];
    // A write that leaves the item as it stands stores nothing and says so
    // (`versions/update-unchanged`).
    if (
      sibling === undefined &&
      this.holds(before.properties, properties) &&
      Object.entries(moves).every(
        ([field, value]) => before[field as keyof DoorItem] === value,
      ) &&
      sourceId === before.source_id
    ) {
      const answer =
        resolution === undefined
          ? answers.updated(this.wire(id), before.tags ?? [])
          : answers.resolved(this.wire(id), resolution, sibling);
      return this.marked(answer);
    }
    this.remember(id, before);
    this.store(id, {
      ...before,
      ...moves,
      properties,
      source_id: sourceId,
      version: before.version + 1,
    });
    return resolution === undefined
      ? answers.updated(this.wire(id), before.tags ?? [])
      : answers.resolved(this.wire(id), resolution, sibling);
  }

  /** A create the door answers without writing: the stored item, which
   *  carries no hydrated edges because nothing was read back with them. */
  private acknowledged(id: string): Answer {
    const { edges: _edges, ...stored } = this.wire(id);
    return this.marked(answers.upserted(stored));
  }

  private marked(answer: Answer): Answer {
    return answer.kind === "json"
      ? {
          ...answer,
          body: {
            ...(answer.body as Record<string, unknown>),
            acknowledged: true,
          },
        }
      : answer;
  }

  /** Whether the properties a write would store are the ones the item holds. */
  private holds(
    held: Record<string, unknown>,
    stored: Record<string, unknown>,
  ): boolean {
    const names = new Set([...Object.keys(held), ...Object.keys(stored)]);
    return [...names].every((name) => same(held[name], stored[name]));
  }

  /** The conflicted copies a keep-both resolution wrote, by id. */
  conflictedCopies(): Array<[string, DoorItem]> {
    return [...this.rows].filter(([, row]) =>
      (row.tags ?? []).includes(CONFLICTED_COPY_TAG),
    );
  }

  /** A read by id, which a device makes to hold an item a refusal named. An item
   *  one the key cannot read reads as absent, and one in the bin says so, as on
   *  the server. */
  read(id: string): Answer {
    const row = this.rows.get(id);
    if (row === undefined || !this.reads(row.type ?? "core.note")) {
      return answers.itemNotFound();
    }
    return row.trashed === true
      ? answers.itemInTheBin()
      : answers.updated(this.wire(id), row.tags ?? []);
  }

  /** A move to another lifecycle state, which takes no version step. */
  transition(id: string, state: string): Answer {
    const row = this.rows.get(id);
    if (!this.shows(row)) {
      // The transition door's own message, which names no id.
      return refusal(404, "item_not_found", "Item not found");
    }
    this.rows.set(id, { ...row, state });
    // The stored item, as the transition door answers it: no hydrated edges.
    const { edges: _edges, ...stored } = this.wire(id);
    return answers.updated(stored, row.tags ?? []);
  }

  /** Drops the snapshot of one version, as the server's version thinning
   *  does: a write naming it is then refused `ancestor_unavailable`. */
  thin(id: string, version: number): void {
    this.snapshots.get(id)?.delete(version);
  }

  /** Moves an item to the bin, as another device's delete would. */
  trash(id: string): void {
    const row = this.rows.get(id);
    if (row !== undefined) this.rows.set(id, { ...row, trashed: true });
  }

  /** Whether a read by id shows this item: live, and of a type the key reads. */
  private shows(row: DoorItem | undefined): row is DoorItem {
    return (
      row !== undefined &&
      row.trashed !== true &&
      this.reads(row.type ?? "core.note")
    );
  }

  private remember(id: string, row: DoorItem): void {
    const kept = this.snapshots.get(id) ?? new Map<number, DoorItem>();
    kept.set(row.version, row);
    this.snapshots.set(id, kept);
  }

  private snapshot(id: string, row: DoorItem): ConflictSnapshotBody {
    return {
      id,
      version: row.version,
      properties: row.properties,
      tier: row.tier ?? "library",
      occurred_at: "2026-01-01T00:00:00.000Z",
      source_id: row.source_id,
      type: row.type ?? "core.note",
    };
  }

  /** An item as the server answers it. */
  wire(id: string): Record<string, unknown> {
    const row = this.rows.get(id)!;
    return wireItem({
      id,
      version: row.version,
      type: row.type,
      properties: row.properties,
      ...(row.source === undefined ? {} : { source: row.source }),
      ...(row.tier === undefined ? {} : { tier: row.tier }),
      ...(row.occurred_at === undefined
        ? {}
        : { occurred_at: row.occurred_at, created_at: CREATED_AT }),
      source_id: row.source_id,
      ...(row.state === undefined ? {} : { state: row.state }),
      ...(row.trashed === true ? { state: "trashed" } : {}),
      ...(row.derivedFrom === undefined
        ? {}
        : {
            edges: {
              "derived-from": {
                data: [
                  wireEdge({
                    id: row.derivedFrom.id,
                    from_id: id,
                    to_id: row.derivedFrom.target,
                    edge_type: "derived-from",
                  }),
                ],
                next_cursor: null,
              },
            },
          }),
    });
  }
}
