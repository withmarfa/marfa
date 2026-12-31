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

const NOTE_MERGE_POLICY = {
  fields: { body: "keep_both_copies", notes: "keep_both_copies" },
  default: "last_writer_wins",
};

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

export interface DoorItem {
  properties: Record<string, unknown>;
  source?: string;
  source_id: string | null;
  type?: string;
  version: number;
  trashed?: boolean;
  tags?: string[];
  tier?: "library" | "feed";
  occurred_at?: string;
  state?: string;
  derivedFrom?: { id: string; target: string };
}

export const CONFLICTED_COPY_TAG = "conflicted-copy";

export interface DoorCreate {
  id?: string;
  type?: string;
  properties: Record<string, unknown>;
  source?: string;
  source_id?: string;
  tier?: "library" | "feed";
  occurred_at?: string;
  version?: number;
  conflicted_copy_of?: string;
  tags?: string[];
}

export function storedTime(sent: string): string {
  return new Date(sent).toISOString();
}

const CREATED_AT = "2026-09-18T00:00:00.000Z";

export interface DoorDecision {
  answer: Answer;
  minted?: string;
}

export class FolderDoor {
  readonly rows = new Map<string, DoorItem>();

  private readonly snapshots = new Map<string, Map<number, DoorItem>>();

  constructor(
    seeded: Iterable<[string, DoorItem]> = [],
    readonly claims: (source: string) => boolean = () => true,
    readonly reads: (type: string) => boolean = () => true,
    /** Names the id and type in the refusal, which the real server never does: a control for a fixture asserting a folder learns nothing of the item. */
    readonly names: boolean = false,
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

  keyed(source: string | undefined, sourceId: string): string | undefined {
    return [...this.rows].find(
      ([, row]) => row.source === source && row.source_id === sourceId,
    )?.[0];
  }

  create(sent: DoorCreate): DoorDecision {
    if (sent.conflicted_copy_of !== undefined) {
      return this.copy({
        ...sent,
        conflicted_copy_of: sent.conflicted_copy_of,
      });
    }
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
      // Asked before anything else about the item, and answered without naming it: the key learns only that it is taken.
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

  /** `POST /items` naming `conflicted_copy_of` (`versions/copy-asked`, `-repeat`, `-id-taken`). */
  copy(
    sent: DoorCreate & { conflicted_copy_of: string; tags?: string[] },
  ): DoorDecision {
    const original = this.rows.get(sent.conflicted_copy_of);
    if (original === undefined || !this.reads(original.type ?? "core.note")) {
      return { answer: answers.itemNotFound() };
    }
    if (sent.id === undefined) {
      return {
        answer: refusal(400, "missing_required_field", "id is required", {
          field: "id",
          errors: [{ path: "/id", message: "Required." }],
        }),
      };
    }
    const held = this.rows.get(sent.id);
    if (held !== undefined) {
      return held.derivedFrom?.target === sent.conflicted_copy_of
        ? { answer: this.acknowledged(sent.id) }
        : {
            answer: refusal(
              409,
              "id_reused",
              "The id names an item that is not a copy asked for of this original",
            ),
          };
    }
    this.store(sent.id, {
      properties: sent.properties,
      source: original.source,
      source_id: null,
      type: sent.type,
      ...(sent.tier === undefined ? {} : { tier: sent.tier }),
      ...(sent.occurred_at === undefined
        ? {}
        : { occurred_at: storedTime(sent.occurred_at) }),
      version: 1,
      tags: [
        ...new Set([
          ...(original.tags ?? []),
          ...(sent.tags ?? []),
          CONFLICTED_COPY_TAG,
        ]),
      ],
      derivedFrom: { id: uuidv7(), target: sent.conflicted_copy_of },
    });
    return {
      answer: answers.created(this.wire(sent.id), this.rows.get(sent.id)!.tags),
      minted: sent.id,
    };
  }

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
      fingerprint?: string;
      version_match?: "exact";
    },
    options: { resolve?: boolean } = {},
  ): Answer {
    const before = this.rows.get(id);
    if (!this.shows(before)) {
      return answers.itemNotFound();
    }
    const sentProperties = this.properties(
      sent.type ?? before.type,
      sent.properties ?? {},
      true,
    );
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
    if (sent.version_match === "exact" && sent.version !== before.version) {
      return answers.staleVersion(this.snapshot(id, before), sent.version);
    }
    if (sent.fingerprint !== undefined && sent.version_match !== "exact") {
      const named =
        sent.version === before.version
          ? before
          : this.snapshots.get(id)?.get(sent.version);
      if (
        named === undefined ||
        this.wireOf(id, named).fingerprint !== sent.fingerprint
      ) {
        return answers.ancestorUnavailable(
          this.snapshot(id, before),
          sent.version,
        );
      }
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
      // Both changed it, whether or not to the same value: the server calls that a collision too and resolves it to the value both wrote.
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

  private acknowledged(id: string): Answer {
    const { edges: _edges, ...stored } = this.wire(id);
    return this.marked(answers.upserted(stored, this.rows.get(id)?.tags ?? []));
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

  private holds(
    held: Record<string, unknown>,
    stored: Record<string, unknown>,
  ): boolean {
    const names = new Set([...Object.keys(held), ...Object.keys(stored)]);
    return [...names].every((name) => same(held[name], stored[name]));
  }

  conflictedCopies(): Array<[string, DoorItem]> {
    return [...this.rows].filter(([, row]) =>
      (row.tags ?? []).includes(CONFLICTED_COPY_TAG),
    );
  }

  read(id: string): Answer {
    const row = this.rows.get(id);
    if (row === undefined || !this.reads(row.type ?? "core.note")) {
      return answers.itemNotFound();
    }
    return row.trashed === true
      ? answers.itemInTheBin()
      : answers.updated(this.wire(id), row.tags ?? []);
  }

  /** The item in any state with the versions it left, oldest first, as `GET /items/{id}?state=any&include=versions` answers. */
  readWithVersions(id: string): Answer {
    const row = this.rows.get(id);
    if (row === undefined || !this.reads(row.type ?? "core.note")) {
      return answers.itemNotFound();
    }
    const left = [...(this.snapshots.get(id)?.values() ?? [])]
      .filter((version) => version.version !== row.version)
      .sort((a, b) => a.version - b.version);
    const read = answers.updated(this.wire(id), row.tags ?? []);
    return read.kind !== "json"
      ? read
      : {
          ...read,
          body: {
            ...(read.body as Record<string, unknown>),
            versions: {
              data: left.map((version) => this.wireOf(id, version)),
              next_cursor: null,
            },
          },
        };
  }

  /** The item's history, oldest first: every version it left and the one it holds. */
  versions(id: string): Answer {
    const row = this.rows.get(id);
    if (row === undefined || !this.reads(row.type ?? "core.note")) {
      return answers.itemNotFound();
    }
    const held = [...(this.snapshots.get(id)?.values() ?? []), row].sort(
      (a, b) => a.version - b.version,
    );
    return {
      kind: "json",
      status: 200,
      body: {
        data: held.map((version) => this.wireOf(id, version)),
        next_cursor: null,
      },
    };
  }

  transition(id: string, state: string): Answer {
    const row = this.rows.get(id);
    if (!this.shows(row)) {
      return refusal(404, "item_not_found", "Item not found");
    }
    this.rows.set(id, { ...row, state });
    const { edges: _edges, ...stored } = this.wire(id);
    return answers.updated(stored, row.tags ?? []);
  }

  /** Earlier versions the server's history holds of `id`, each answered with its own fingerprint. */
  keepHistory(id: string, versions: DoorItem[]): void {
    for (const version of versions) this.remember(id, version);
  }

  thin(id: string, version: number): void {
    this.snapshots.get(id)?.delete(version);
  }

  trash(id: string): void {
    const row = this.rows.get(id);
    if (row !== undefined) this.rows.set(id, { ...row, trashed: true });
  }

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

  wire(id: string): Record<string, unknown> {
    return this.wireOf(id, this.rows.get(id)!);
  }

  private wireOf(id: string, row: DoorItem): Record<string, unknown> {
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
