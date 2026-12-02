import type { Answer, RecordedRequest, SseFrame } from "./scripted-server.js";

/**
 * The bodies the scripted server gives back, in the shapes the real server
 * serves them.
 *
 * Every builder here is checked against a live server by `fidelity.test.ts`
 * for the cases a live server can be made to produce. The field names are the
 * ones the server serves at this commit, not the names the vocabulary settles
 * on: a fixture that renamed a field would be testing a server nobody runs.
 */

export interface WireItemOptions {
  id: string;
  type?: string;
  properties?: Record<string, unknown>;
  state?: string;
  tier?: string;
  version?: number;
  source?: string;
  source_id?: string | null;
  occurred_at?: string;
  created_at?: string;
  updated_at?: string;
  /** When the item or a row of its tables last changed; its update where the fixture names none. */
  last_activity_at?: string;
  /** When the item went to the bin; null where the fixture names none. */
  trashed_at?: string | null;
  /** Null leaves the field out, as a server from before it does. */
  read_only?: boolean | null;
  /** The page at the sign-in address. A stand-in: fidelity compares presence. */
  web_url?: string;
  /** `marfa://`, an instance id, then the item's id. A stand-in, as `web_url` is. */
  app_url?: string;
  /** The edges the server hydrates onto the item, keyed by edge type. */
  edges?: Record<string, unknown>;
}

const EPOCH = "2026-09-18T00:00:00.000Z";

/** The source a served item carries where a fixture names none. */
export const SERVED_SOURCE = "device-fixtures";

export function wireItem(options: WireItemOptions): Record<string, unknown> {
  const at = options.occurred_at ?? EPOCH;
  return {
    id: options.id,
    type: options.type ?? "core.note",
    properties: options.properties ?? {
      title: options.id,
      body: `body of ${options.id}`,
    },
    state: options.state ?? "active",
    tier: options.tier ?? "library",
    version: options.version ?? 1,
    schema_version: 1,
    source: options.source ?? SERVED_SOURCE,
    // Omitted rather than null: the server leaves out a column it has nothing
    // for, and absent and null are two different things to a device.
    ...(options.source_id === undefined || options.source_id === null
      ? {}
      : { source_id: options.source_id }),
    occurred_at: at,
    created_at: options.created_at ?? at,
    updated_at: options.updated_at ?? at,
    last_activity_at: options.last_activity_at ?? options.updated_at ?? at,
    trashed_at: options.trashed_at ?? null,
    // No connector registration holds a scripted item read only unless a
    // fixture says so, and null stands for a server that leaves the field out.
    ...(options.read_only === null
      ? {}
      : { read_only: options.read_only ?? false }),
    web_url: options.web_url ?? `https://marfa.example/i/${options.id}`,
    app_url: options.app_url ?? `marfa://instance/${options.id}`,
    // Present and empty, which is what the server answers for an item with no
    // edges. Absent would be a different thing to a device, and this is the
    // shape every door that returns an item returns.
    edges: options.edges ?? {},
  };
}

export interface WireEdgeOptions {
  id: string;
  from_id: string;
  to_id: string;
  edge_type?: string;
  version?: number;
  properties?: Record<string, unknown>;
  created_at?: string;
  updated_at?: string;
}

/** An edge as the server answers one, on every door that returns an edge. */
export function wireEdge(options: WireEdgeOptions): Record<string, unknown> {
  return {
    id: options.id,
    from_id: options.from_id,
    to_id: options.to_id,
    edge_type: options.edge_type ?? "references",
    properties: options.properties ?? {},
    created_at: options.created_at ?? EPOCH,
    updated_at: options.updated_at ?? options.created_at ?? EPOCH,
    version: options.version ?? 1,
  };
}

export function withMetadata(
  item: Record<string, unknown>,
  tags: string[] = [],
  extensions: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    item,
    // `item_id` and `extensions` both, because the server answers both on
    // every door that carries metadata. A scripted block holding only tags
    // let a device read `metadata.item_id` and be green here.
    metadata: { item_id: item.id, tags, extensions },
  };
}

export function itemsPage(
  rows: Array<{ item: Record<string, unknown>; tags?: string[] }>,
  options: { nextCursor?: string } = {},
): Answer {
  return {
    kind: "json",
    status: 200,
    body: {
      data: rows.map((row) => withMetadata(row.item, row.tags ?? [])),
      next_cursor: options.nextCursor ?? null,
    },
  };
}

/**
 * A page of `GET /edges`, the listing a hydration walks for an edge type it
 * holds whole.
 */
export function edgesPage(
  edges: Array<Record<string, unknown>>,
  options: { nextCursor?: string } = {},
): Answer {
  return {
    kind: "json",
    status: 200,
    body: { data: edges, next_cursor: options.nextCursor ?? null },
  };
}

export function wireType(
  id: string,
  options: {
    parent?: string;
    /** The title field the type declares, `title` unless named; `null` where
     *  it declares none. */
    titleField?: string | null;
    bodyField?: string;
    /** Absent where the type does not declare it. */
    nameFromBody?: boolean;
    /** The icon ID the type declares; absent where it declares none. */
    icon?: string;
    /** The plural the type declares; absent where it declares none, as the
     *  list answers it (`types/list-declared-plural`). */
    plural?: string;
    fields?: Record<string, unknown>;
    /** Declared tables, without inherited tables or generated labels. */
    tables?: Record<string, unknown>;
    /** Which fields collide how. What decides whether a resolution names a
     *  sibling (`queue-and-verdicts/success-conflicted`), so a scripted type without one
     *  describes a server that cannot keep both copies. */
    mergePolicy?: { fields: Record<string, string>; default: string };
    /** The retention policy the type declares; absent where it declares none. */
    retentionPolicy?: Record<string, unknown>;
    /** Overrides the fixture's platform or registered provenance. */
    provenance?: Record<string, unknown>;
    /** Overrides what the listing says of creating items of the type. */
    creatable?: boolean;
    /** The `revision` the listing answers; absent where the type has none. */
    revision?: string;
  } = {},
): Record<string, unknown> {
  // Core and system roots are shipped; the other fixture roots model registrations.
  const shipped = id.startsWith("core.") || id.startsWith("system.");
  const label = id.split(".").at(-1) ?? id;
  return {
    id,
    ...(options.parent === undefined ? {} : { parent: options.parent }),
    label,
    ...(options.plural === undefined ? {} : { plural: options.plural }),
    description: `the ${id} type`,
    version: 1,
    fields: options.fields ?? {
      title: { type: "string", description: "Heading or title" },
      body: { type: "string", description: "The body", required: true },
    },
    // `body_field` only where the type declares one. A default would put it
    // on every type, and the server puts it on the ones that have a body:
    // `core.entity.person` has none, so a scripted default is a hint a
    // device could read and not find.
    display_hints: {
      ...(options.titleField === null
        ? {}
        : { title_field: options.titleField ?? "title" }),
      ...(options.bodyField === undefined
        ? {}
        : { body_field: options.bodyField }),
      ...(options.nameFromBody === undefined
        ? {}
        : { name_from_body: options.nameFromBody }),
      ...(options.icon === undefined ? {} : { icon: options.icon }),
    },
    ...(options.tables === undefined ? {} : { tables: options.tables }),
    ...(options.retentionPolicy === undefined
      ? {}
      : { retention_policy: options.retentionPolicy }),
    merge_policy: options.mergePolicy ?? {
      fields: { body: "keep_both_copies" },
      default: "last_writer_wins",
    },
    own_roles: [],
    creatable: options.creatable ?? !/^(system|app)\./.test(id),
    ...(options.revision === undefined ? {} : { revision: options.revision }),
    provenance:
      options.provenance ??
      (shipped
        ? { origin: "platform", plugin: null, created_by: null }
        : {
            origin: "registered",
            plugin: null,
            created_by: { kind: "key", id: "fixture-key", name: "Fixture key" },
          }),
  };
}

const FILE_FIELDS = {
  blob_ref: {
    type: "string",
    label: "Blob Reference",
    description:
      "A reference to the file's contents, written as sha256: followed by the hex digest.",
    required: true,
  },
  mime_type: {
    type: "string",
    label: "MIME Type",
    description: "The file's MIME type, such as application/pdf.",
    required: true,
  },
  title: {
    type: "string",
    description: "The file's name or title.",
  },
  description: {
    type: "string",
    description: "What the file contains.",
  },
  url: {
    type: "url",
    label: "URL",
    description: "Web address",
  },
  source_url: {
    type: "url",
    label: "Source URL",
    description: "Where the file came from.",
  },
  author: {
    type: "string",
    description: "Who made the file.",
  },
  language: {
    type: "string",
    description: "BCP 47 language code",
    format: "bcp47",
  },
  notes: {
    type: "string",
    description: "Your own comments, kept apart from the file's details.",
  },
  extracted_text: {
    type: "string",
    description:
      "Text the server reads out of the file, such as document text or the words in an image.",
  },
  executable: {
    type: "boolean",
    description:
      "Whether the file may be run as a program. Absent means it may not.",
  },
  size_bytes: {
    type: "integer",
    label: "Size",
    description:
      "The size of the file in bytes, set by the server once the instance holds the file's bytes.",
  },
};

/**
 * The types the device fixtures declare, as one list.
 *
 * One definition, read by the catalog the scripted server serves and by the
 * fidelity comparison that holds it against the real registry. Two copies is
 * how the catalog came to carry a `core.note` with two fields while the
 * comparison held a different one with two others, and neither noticed.
 */
export const SCRIPTED_TYPES: ReadonlyArray<Record<string, unknown>> = [
  wireType("core.note", {
    plural: "Notes",
    bodyField: "body",
    icon: "lucide:sticky-note",
    // The four the deployment seeds `core.note` with. Mirrored rather than
    // abbreviated: a device resolving a title field reads this registry, and
    // a scripted type thinner than the real one is a registry no server
    // serves.
    fields: {
      body: { type: "string", description: "The text of the note." },
      title: { type: "string", description: "The note's heading." },
      language: {
        type: "string",
        description: "BCP 47 language code",
        format: "bcp47",
      },
      notes: {
        type: "string",
        description: "Your own comments, kept apart from the note's text.",
      },
    },
    mergePolicy: {
      fields: { body: "keep_both_copies", notes: "keep_both_copies" },
      default: "last_writer_wins",
    },
  }),
  // A body kept in a property other than `body`, as `core.event`'s is.
  wireType("core.event", {
    plural: "Events",
    bodyField: "description",
    icon: "lucide:calendar",
    fields: {
      title: {
        type: "string",
        description: "The name of the event.",
        required: true,
      },
      description: {
        type: "string",
        description: "A short description of the event.",
      },
      starts_at: { type: "datetime", label: "Starts" },
    },
    mergePolicy: {
      fields: { notes: "keep_both_copies" },
      default: "last_writer_wins",
    },
  }),
  // No title of its own, and a body that does not name it.
  wireType("core.highlight", {
    plural: "Highlights",
    titleField: null,
    bodyField: "text",
    nameFromBody: false,
    icon: "lucide:highlighter",
    fields: {
      text: {
        type: "string",
        description: "The highlighted passage, as Markdown.",
        required: true,
      },
      note: { type: "string", description: "Your note on the passage." },
    },
  }),
  wireType("core.file", {
    titleField: "title",
    icon: "lucide:file",
    fields: FILE_FIELDS,
    mergePolicy: { fields: {}, default: "last_writer_wins" },
  }),
  wireType("core.file.webpage", {
    parent: "core.file",
    titleField: "title",
    icon: "lucide:globe",
    fields: FILE_FIELDS,
    mergePolicy: { fields: {}, default: "last_writer_wins" },
  }),
  wireType("core.file.image", {
    parent: "core.file",
    titleField: "title",
    fields: {
      ...FILE_FIELDS,
      width: {
        type: "integer",
        description:
          "Width in pixels. The server fills it in from the file if you leave it out.",
      },
      height: {
        type: "integer",
        description:
          "Height in pixels. The server fills it in from the file if you leave it out.",
      },
      latitude: {
        type: "number",
        description: "Latitude of what the image shows.",
      },
      longitude: {
        type: "number",
        description: "Longitude of what the image shows.",
      },
      altitude: {
        type: "number",
        description: "The altitude of what the image shows, in meters.",
      },
      thumbnail: {
        type: "thumbnail",
        description:
          "A small preview of the image, supplied by whoever saved it.",
      },
    },
    mergePolicy: { fields: {}, default: "last_writer_wins" },
  }),
  wireType("core.bookmark", {
    plural: "Bookmarks",
    icon: "lucide:bookmark",
    titleField: "title",
    bodyField: "body",
    fields: {
      url: { type: "string", format: "url", label: "URL" },
      body: { type: "string" },
      title: { type: "string" },
      description: { type: "string" },
    },
  }),
];

/**
 * A registered type declaring a thumbnail (`device/thumbnail-from-item`). A function of
 * its id, because the fidelity comparison registers the same type on the
 * real server under an id of its own run.
 */
export function snapshotType(id = "user.snapshot"): Record<string, unknown> {
  // A registered type carries no description and no merge policy unless its
  // registration names them, and the shipped types have both.
  const {
    description: _description,
    merge_policy: _mergePolicy,
    ...row
  } = wireType(id, {
    titleField: "title",
    fields: {
      title: { type: "string" },
      thumbnail: { type: "thumbnail" },
    },
  });
  return row;
}

/** One scripted type by id, for a comparison against the served one. */
export function scriptedType(id: string): Record<string, unknown> {
  const found = SCRIPTED_TYPES.find((row) => row.id === id);
  if (found === undefined) {
    throw new Error(
      `no scripted type ${id}: a comparison against it would be against nothing`,
    );
  }
  return found;
}

/**
 * The audio and video file types, which only the fixtures that type a file by
 * its MIME type register. They stay out of `SCRIPTED_TYPES` so the catalog
 * every other fixture reads is the one it always was.
 */
export const MEDIA_FILE_TYPES: ReadonlyArray<Record<string, unknown>> = [
  wireType("core.file.audio", {
    parent: "core.file",
    titleField: "title",
    fields: {
      ...FILE_FIELDS,
      duration: {
        type: "number",
        description:
          "Length in seconds. The server fills it in from the file if you leave it out.",
      },
    },
    mergePolicy: { fields: {}, default: "last_writer_wins" },
  }),
  wireType("core.file.video", {
    parent: "core.file",
    titleField: "title",
    fields: {
      ...FILE_FIELDS,
      width: {
        type: "integer",
        description:
          "Width in pixels. The server fills it in from the file if you leave it out.",
      },
      height: {
        type: "integer",
        description:
          "Height in pixels. The server fills it in from the file if you leave it out.",
      },
      duration: {
        type: "number",
        description:
          "Length in seconds. The server fills it in from the file if you leave it out.",
      },
    },
    mergePolicy: { fields: {}, default: "last_writer_wins" },
  }),
];

/** The scripted types, and any a fixture registers beside them. */
export function typeCatalog(
  registered: ReadonlyArray<Record<string, unknown>> = [],
): Answer {
  return {
    kind: "json",
    status: 200,
    body: { data: [...SCRIPTED_TYPES, ...registered], next_cursor: null },
  };
}

/** An edge type as `GET /edge-types` lists it. */
export interface WireEdgeType {
  id: string;
  label: string;
  reverse_label: string;
  cardinality: "one-to-one" | "one-to-many" | "many-to-one" | "many-to-many";
  from_type_constraints: string[];
  to_type_constraints: string[];
  cascade_on_delete: "cascade" | "orphan" | "block" | "with-hosts";
  property_schema: Record<string, unknown>;
  reverse_name?: string;
  written_from: "from" | "to" | "none";
  shipped: boolean;
  acyclic: boolean;
  flat: boolean;
}

/**
 * An edge type as the listing answers one registered through
 * `POST /edge-types` (`edges/types-list` and `edges/types-written-at-listed`): every endpoint taken, orphaned
 * on delete, no properties and written at its source unless named.
 */
export function edgeType(
  id: string,
  options: Partial<Omit<WireEdgeType, "id">> = {},
): WireEdgeType {
  return {
    id,
    label: id,
    reverse_label: options.label ?? id,
    cardinality: "many-to-many",
    from_type_constraints: ["*"],
    to_type_constraints: ["*"],
    cascade_on_delete: "orphan",
    property_schema: {},
    written_from: "from",
    shipped: false,
    acyclic: false,
    flat: false,
    ...options,
  };
}

function shipped(
  id: string,
  label: string,
  reverse_label: string,
  options: Partial<
    Omit<WireEdgeType, "id" | "label" | "reverse_label" | "shipped">
  > = {},
): WireEdgeType {
  return edgeType(id, { label, reverse_label, shipped: true, ...options });
}

/** The shipped edge types as `GET /edge-types` lists them, which
 *  `fidelity.test.ts` holds to the real listing. */
export const SCRIPTED_EDGE_TYPES: ReadonlyArray<WireEdgeType> = [
  shipped("about", "About", "Subject Of"),
  shipped("attached-to", "Attached To", "Attachments", {
    reverse_name: "has-attachment",
    cascade_on_delete: "with-hosts",
    property_schema: {
      position: {
        type: "number",
        description:
          "Where the attachment comes among the item's attachments, such as the page number of a scan.",
      },
    },
  }),
  shipped("comments-on", "Comment On", "Comments", {
    cardinality: "many-to-one",
    cascade_on_delete: "with-hosts",
  }),
  shipped("derived-from", "Derived From", "Basis For"),
  shipped("excerpt-of", "Excerpt From", "Excerpts", {
    cardinality: "many-to-one",
  }),
  shipped("in-collection", "In Collection", "Contents", {
    to_type_constraints: ["role:container"],
    flat: true,
    property_schema: {
      position: {
        type: "number",
        description: "Where the item comes among the container's members.",
      },
    },
  }),
  shipped("in-folder", "In Folder", "Folder Contents", {
    written_from: "none",
    to_type_constraints: ["system.folder"],
    property_schema: {
      path: {
        type: "string",
        description: "The file's path from the folder's root.",
      },
      form: {
        type: "object",
        description:
          "How the file writes its frontmatter: its keys in order and each value's style, with no values.",
      },
    },
  }),
  shipped("in-thread", "In Thread", "Messages", {
    cardinality: "many-to-one",
    property_schema: {
      position: {
        type: "number",
        description: "Where the message comes in the thread.",
      },
    },
  }),
  shipped("parent-of", "Children", "Parent", {
    cardinality: "one-to-many",
    cascade_on_delete: "cascade",
    reverse_name: "child-of",
    written_from: "to",
    acyclic: true,
  }),
  shipped("references", "References", "Referenced By"),
  shipped("supersedes", "Supersedes", "Superseded By", {
    cardinality: "one-to-one",
    acyclic: true,
  }),
];

/** The shipped edge types, and any a fixture registers beside them. */
export function edgeTypeCatalog(
  registered: ReadonlyArray<WireEdgeType> = [],
): Answer {
  return {
    kind: "json",
    status: 200,
    body: { data: [...SCRIPTED_EDGE_TYPES, ...registered], next_cursor: null },
  };
}

export function refusal(
  status: number,
  code: string,
  message: string,
  details?: Record<string, unknown>,
): Answer {
  return {
    kind: "json",
    status,
    body: {
      error: { code, message, ...(details === undefined ? {} : { details }) },
    },
  };
}

export const connected: SseFrame = { comment: "connected" };

export function streamCursor(cursor: string): SseFrame {
  return {
    event: "stream_cursor",
    data: { event_type: "stream_cursor", cursor },
  };
}

/**
 * The frame that ends a replay, naming how far it reached, frames withheld
 * from this reader included. `null` where the server knew no position.
 */
export function streamLive(cursor: string | null): SseFrame {
  return { event: "stream_live", data: { event_type: "stream_live", cursor } };
}

export function itemEvent(
  id: string,
  kind: string,
  item: Record<string, unknown>,
  options: { tags?: string[] } = {},
): SseFrame {
  // The sidecar rides on every item frame, empty or not, so a device can learn
  // that an item's tags were cleared. A frame without it is a shape the server
  // does not send.
  // The frame publishes the stored item, and the stored item has no hydrated
  // edges: `edges` rides on the doors that were asked to include them and on
  // nothing else. Left on, a device could read a frame's edge block and find
  // nothing there in production.
  const { edges: _hydrated, ...stored } = item;
  return {
    id,
    event: kind,
    // The same metadata block every other door carries, built the same way.
    // A frame whose metadata held only tags is a shape the server does not
    // send.
    data: { event_type: kind, ...withMetadata(stored, options.tags ?? []) },
  };
}

/** An edge's event, as the server publishes it: the event type and the edge. */
export function edgeEvent(
  id: string,
  kind: string,
  edge: Record<string, unknown>,
): SseFrame {
  return { id, event: kind, data: { event_type: kind, edge } };
}

export function catchupTooOld(
  minRetainedId: string,
  requested: string,
): SseFrame {
  // No `id:`, as on the real stream (`events/catchup-too-old-no-id`): a client
  // that ignores the frame reconnects with the cursor it held and is refused
  // again.
  return {
    event: "catchup_too_old",
    data: {
      event_type: "catchup_too_old",
      min_retained_id: minRetainedId,
      requested,
    },
  };
}

/** The instance the scripted server's root names unless a fixture names another. */
export const SCRIPTED_INSTANCE = "00000000-0000-7000-8000-000000000000";

/**
 * The terminal frame a cursor past the log's head gets, which is what a
 * device holds after the server is restored behind it (`events/cursor-ahead`).
 */
export function cursorAhead(requested: string, head: string): SseFrame {
  return {
    event: "cursor_ahead",
    data: { event_type: "cursor_ahead", requested, head },
  };
}

export const SCRIPTED_REACH = "a".repeat(64);

export function copyFrame(frame: SseFrame): SseFrame {
  const data = frame.data;
  if (data === null || typeof data !== "object") return frame;
  const payload = data as Record<string, unknown>;
  if (
    payload.event_type === "stream_cursor" ||
    payload.event_type === "stream_live"
  ) {
    return {
      ...frame,
      data: {
        ...payload,
        instance_id: SCRIPTED_INSTANCE,
        reach: SCRIPTED_REACH,
      },
    };
  }
  return "item" in payload
    ? {
        ...frame,
        data: {
          ...payload,
          listed: "listed" in payload ? payload.listed : true,
        },
      }
    : frame;
}

export function copyHeadRead(cursor: string): Answer {
  return {
    kind: "sse",
    frames: [
      connected,
      copyFrame(streamCursor(cursor)),
      copyFrame(streamLive(cursor)),
    ],
  };
}

export function copyReplay(head: string, frames: SseFrame[]): Answer {
  return {
    kind: "sse",
    frames: [
      connected,
      copyFrame(streamCursor(head)),
      ...frames.map(copyFrame),
      copyFrame(streamLive(head)),
    ],
  };
}

export function copyIncompleteReplay(head: string, frames: SseFrame[]): Answer {
  return {
    kind: "sse",
    frames: [
      connected,
      copyFrame(streamCursor(head)),
      ...frames.map(copyFrame),
    ],
  };
}

export function copyLiveReplay(
  head: string,
  frames: SseFrame[],
  live: string | null = head,
): Answer {
  return {
    kind: "sse",
    hold: true,
    frames: [
      connected,
      copyFrame(streamCursor(head)),
      ...frames.map(copyFrame),
      copyFrame(streamLive(live)),
    ],
  };
}

export function copyStreamCursor(cursor: string): SseFrame {
  return copyFrame(streamCursor(cursor));
}
export function copyStreamLive(cursor: string | null): SseFrame {
  return copyFrame(streamLive(cursor));
}
export function copyItemEvent(
  id: string,
  kind: string,
  item: Record<string, unknown>,
  options: { tags?: string[]; listed?: boolean } = {},
): SseFrame {
  const frame = itemEvent(id, kind, item, options);
  return {
    ...frame,
    data: {
      ...(frame.data as Record<string, unknown>),
      listed: options.listed ?? true,
    },
  };
}

export function copyHeldLog(
  frames: SseFrame[],
): (request: RecordedRequest) => Answer {
  return (request) => {
    const after = BigInt(request.headers["last-event-id"] ?? "0");
    const head = frames
      .reduce(
        (last, frame) =>
          frame.id !== undefined && BigInt(frame.id) > last
            ? BigInt(frame.id)
            : last,
        after,
      )
      .toString();
    return copyLiveReplay(
      head,
      frames.filter(
        (frame) => frame.id !== undefined && BigInt(frame.id) > after,
      ),
    );
  };
}

export function certifiedRead(
  answer: Answer,
  expectedContract?: string,
): Answer {
  if (answer.kind === "gated")
    return { ...answer, then: certifiedRead(answer.then, expectedContract) };
  if (
    answer.kind === "json" &&
    answer.contract !== undefined &&
    answer.contract !== expectedContract
  )
    return answer;
  if (
    answer.kind !== "json" ||
    !(
      (answer.status >= 200 && answer.status < 300) ||
      answer.status === 403 ||
      answer.status === 404
    )
  )
    return answer;
  const listed = (value: unknown): unknown => {
    if (value === null || typeof value !== "object" || Array.isArray(value))
      return value;
    const row = value as Record<string, unknown>;
    if (!("item" in row)) return row;
    return {
      ...row,
      listed: "listed" in row ? row.listed : true,
      ...(Array.isArray(row.neighbors)
        ? { neighbors: row.neighbors.map(listed) }
        : {}),
    };
  };
  let body = listed(answer.body);
  if (
    body !== null &&
    typeof body === "object" &&
    "data" in body &&
    Array.isArray(body.data)
  ) {
    body = { ...body, data: body.data.map(listed) };
  }
  return {
    ...answer,
    body,
    headers: {
      ...answer.headers,
      "X-Marfa-Reach": SCRIPTED_REACH,
      "Cache-Control": "no-store",
    },
  };
}

/**
 * What `POST /items/bulk-get` answers for ids whose reads by id answer
 * `reads`, in the order the request named them. The server resolves each id
 * as a read by id does, so a `200` gives the id's item and a `404` leaves the
 * id out (`items/bulk-get` and `items/bulk-get-omits`), but for a hidden
 * item, which it leaves out unless `include` names `hidden`
 * (`items/bulk-get-system`). Any other answer is the whole request's. Under a
 * reach the answer is certified only where every read was, and then
 * carries `listed` beside `data` (`reach/listed-bulk-get`).
 */
export function bulkGetOf(
  reads: Answer[],
  options: { withReach: boolean; hidden: boolean },
): Answer {
  const gated = reads.filter((read) => read.kind === "gated");
  if (gated.length > 0)
    return {
      kind: "gated",
      until: Promise.all(gated.map((read) => read.until)).then(() => undefined),
      then: bulkGetOf(
        reads.map((read) => (read.kind === "gated" ? read.then : read)),
        options,
      ),
    };
  const items: unknown[] = [];
  const metadata: unknown[] = [];
  const listed: unknown[] = [];
  let certified = options.withReach;
  let contract: string | string[] | null | undefined;
  for (const read of reads) {
    if (read.kind !== "json" || (read.status !== 200 && read.status !== 404))
      return read;
    contract ??= read.contract;
    const proof = Object.entries(read.headers ?? {}).find(
      ([name]) => name.toLowerCase() === "x-marfa-reach",
    )?.[1];
    if (proof !== SCRIPTED_REACH) certified = false;
    if (read.status === 404) continue;
    const row = read.body as {
      item: Record<string, unknown>;
      metadata?: unknown;
      listed?: unknown;
    };
    if (
      !options.hidden &&
      typeof row.item.type === "string" &&
      (row.item.type.startsWith("system.") || row.item.type.startsWith("app."))
    )
      continue;
    items.push(row.item);
    metadata.push(
      row.metadata ?? { item_id: row.item.id, tags: [], extensions: {} },
    );
    listed.push(row.listed ?? true);
  }
  return {
    kind: "json",
    status: 200,
    body: { data: items, metadata, ...(certified ? { listed } : {}) },
    ...(contract === undefined ? {} : { contract }),
    ...(certified
      ? {
          headers: {
            "X-Marfa-Reach": SCRIPTED_REACH,
            "Cache-Control": "no-store",
          },
        }
      : {}),
  };
}

/** The head read a hydration performs before it takes its snapshot. */
export function headRead(cursor: string): Answer {
  return { kind: "sse", frames: [connected, streamCursor(cursor)] };
}

/** A replay: the head, then the events after the cursor. */
export function replay(head: string, frames: SseFrame[]): Answer {
  return { kind: "sse", frames: [connected, streamCursor(head), ...frames] };
}

/**
 * A replay as a real server completes one: the head, the events after the
 * cursor, the marker naming how far the replay reached, and the stream held
 * open for what comes next. `replay` is a stream that ends before its marker.
 */
export function liveReplay(
  head: string,
  frames: SseFrame[],
  live: string | null = head,
): Answer {
  return {
    kind: "sse",
    hold: true,
    frames: [connected, streamCursor(head), ...frames, streamLive(live)],
  };
}

/**
 * A held stream that answers each request from the cursor it names, as the
 * server's log does: every frame after `Last-Event-ID`. A fixed answer would
 * give a device that opened the stream again either nothing or every frame
 * again, whatever it had taken, and neither is what the server does.
 */
export function heldLog(
  frames: SseFrame[],
): (request: RecordedRequest) => Answer {
  return (request) => {
    const after = BigInt(request.headers["last-event-id"] ?? "0");
    return {
      kind: "sse",
      hold: true,
      frames: [
        connected,
        ...frames.filter(
          (frame) => frame.id !== undefined && BigInt(frame.id) > after,
        ),
      ],
    };
  };
}

/**
 * A snapshot inside a 409 envelope, as the real server writes one.
 *
 * The three item fields are here because the version check covers them
 * (`versions/collision-item-field`) and a collision can name one, so the
 * envelope carries both sides' values. `fidelity.test.ts` is what makes that a requirement
 * rather than a nicety: a field the real server sends and the scripted one
 * does not is a device read that goes green here and meets nothing there.
 */
export interface ConflictSnapshotBody {
  /** The item: a create names a natural key and not an id, and learns from
   *  this which item refused it (`queue-and-verdicts/landed-refused`). */
  id: string;
  version: number;
  properties: Record<string, unknown>;
  tier: "library" | "feed";
  occurred_at: string;
  source_id: string | null;
  /** The type the item had at this version: a stale move onto an item moved
   *  since collides on it, and the envelope shows both sides. */
  type: string;
}

/**
 * The two 409 envelopes, the refusals and the failures a device has to
 * classify. Named here rather than inline in a fixture so `fidelity.test.ts`
 * can hold every one of them against the real server's answer for the same
 * case.
 */
export const answers = {
  /** The root, answering the contract it is given, as the instance named. */
  root: (
    contract: unknown,
    instanceId: string = SCRIPTED_INSTANCE,
    maxRequestBytes: number | null = 1_048_576,
  ): Answer => ({
    kind: "json",
    status: 200,
    body: {
      name: "Marfa",
      version: "dev",
      instance_id: instanceId,
      contract,
      features: ["items"],
      unread_types: [],
      ...(maxRequestBytes === null
        ? {}
        : { max_request_bytes: maxRequestBytes }),
    },
  }),
  created: (item: Record<string, unknown>, tags: string[] = []): Answer => ({
    kind: "json",
    status: 201,
    // Through `withMetadata` rather than a metadata block written here, so
    // the block a write answers with is the one every other door answers
    // with. A second hand-written copy drifts silently: it holds whichever
    // fields it was written with while the server answers the current set.
    body: withMetadata(item, tags),
  }),
  updated: (item: Record<string, unknown>, tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: withMetadata(item, tags),
  }),
  /** A create whose natural key resolved an item the server holds: `200` and
   *  that item, under its own id, as an update answers
   *  (`items/natural-key-upsert`). */
  upserted: (item: Record<string, unknown>, tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: withMetadata(item, tags),
  }),
  /** A create naming an `id` that is not the item its natural key resolves:
   *  refused rather than written onto either item. */
  idNotTheKeys: (
    requestedId: string,
    existingId: string,
    source: string,
    sourceId: string,
  ): Answer =>
    refusal(
      400,
      "validation_error",
      "Request `id` does not match the item resolved by (source, source_id)",
      {
        field: "id",
        requested_id: requestedId,
        existing_id: existingId,
        source,
        source_id: sourceId,
      },
    ),
  resolved: (
    item: Record<string, unknown>,
    strategy: Record<string, string>,
    conflictedCopyId?: string,
  ): Answer => ({
    kind: "json",
    status: 200,
    body: {
      ...withMetadata(item),
      conflict_resolution: {
        // The fields that collided, which a device reports as what the
        // server resolved (`queue-and-verdicts/success-merged` and `queue-and-verdicts/whole-values-sent`). Derived from
        // the strategy rather than passed separately: the server answers
        // both and they name the same fields, so two arguments would let a
        // fixture script a resolution whose two halves disagreed.
        fields: Object.keys(strategy).sort(),
        strategy,
        ...(conflictedCopyId === undefined
          ? {}
          : { conflicted_copy_id: conflictedCopyId }),
      },
    },
  }),
  versionConflict: (
    current: ConflictSnapshotBody,
    ancestor: ConflictSnapshotBody,
    conflictingFields: string[],
    mergePolicy: { fields: Record<string, string>; default: string },
  ): Answer => ({
    kind: "json",
    status: 409,
    body: {
      error: {
        code: "version_conflict",
        message: "The item has been modified since the version you read",
      },
      current,
      ancestor,
      conflicting_fields: conflictingFields,
      merge_policy: mergePolicy,
    },
  }),
  /** An update sent with `version_match: "exact"` at a version the item has
   *  moved past: the item as it now stands, and nothing to merge against. */
  staleVersion: (
    current: ConflictSnapshotBody,
    requestedVersion: number,
  ): Answer => ({
    kind: "json",
    status: 409,
    body: {
      error: {
        code: "version_conflict",
        message:
          `Version ${String(requestedVersion)} is stale; current version is ` +
          `${String(current.version)}. Re-read the item and send again at version ${String(current.version)}.`,
      },
      current,
    },
  }),
  /** An edge the server already holds between the same two items under the
   *  same type, refused rather than made twice. */
  edgeDuplicate: (edge: {
    from_id: string;
    to_id: string;
    edge_type: string;
  }): Answer =>
    refusal(
      400,
      "edge_constraint_violation",
      `Edge "${edge.edge_type}" already exists between these items`,
      { ...edge, constraint: "duplicate" },
    ),
  /** A second edge at an end its type holds one at, a second parent say
   *  (`edges/card-to-held`). */
  edgeCardinality: (edge: { to_id: string; edge_type: string }): Answer =>
    refusal(
      400,
      "edge_constraint_violation",
      `Edge "${edge.edge_type}" is one-to-many on the to side; the to item already has an inbound edge of this type`,
      { ...edge, constraint: "cardinality" },
    ),
  /** An edge write refused by the edge type's half of the dual gate
   *  (`edges/write-edge-type`). */
  edgePermissionDenied: (edgeType: string): Answer =>
    refusal(
      403,
      "edge_type_not_permitted",
      `Missing edge.${edgeType}:write permission`,
      { edge_type: edgeType, required: "write" },
    ),
  /** An edge update naming no properties and moving no end (`edges/update-empty`). */
  edgeChangesNothing: (): Answer =>
    refusal(
      400,
      "missing_required_field",
      "properties is required where no end moves",
      { field: "properties" },
    ),
  /** An item read by id that the server does not hold, or holds of a type
   *  the key may not read (`keys-and-oauth/unreadable-as-missing`). */
  itemNotFound: (): Answer => refusal(404, "item_not_found", "Item not found"),
  /** An item read by id that is in the bin, to a key that may read its type: the
   *  same refusal, naming the bin and the way to read it. */
  itemInTheBin: (): Answer =>
    refusal(
      404,
      "item_not_found",
      "This item is in the trash. Read it with state=trashed, or restore it.",
      { trashed: true },
    ),
  /** An edge end a move names that the server does not hold (`edges/move-end-missing`). */
  edgeEndNotFound: (end: "from" | "to", id: string): Answer =>
    refusal(404, "item_not_found", `Edge ${end} item not found: ${id}`),
  /** A move of an edge end whose type holds more than one at the end that
   *  stays (`edges/move-many`). */
  edgeMoveRefused: (field: "from_id" | "to_id", message: string): Answer =>
    refusal(400, "validation_error", message, {
      errors: [{ path: field, message }],
    }),
  /** `GET /keys/current`: the key the request bears, its edge grants and
   *  its type grants as named. */
  currentKey: (
    id: string,
    edgePermissions: Record<string, "read" | "write">,
    typePermissions: Record<string, "read" | "write" | "none"> = {
      "*": "write",
    },
  ): Answer => ({
    kind: "json",
    status: 200,
    body: {
      id,
      label: "device fixtures",
      source: SERVED_SOURCE,
      sources: [],
      permissions: [],
      default_tier: "library",
      type_permissions: typePermissions,
      extension_permissions: {},
      edge_permissions: edgePermissions,
      metadata_permissions: {},
      created_at: EPOCH,
      expires_at: null,
      last_used_at: null,
    },
  }),
  /** A stale edge update: the edge as it now stands under `current`, and no
   *  ancestor, fields or policy, because an edge has no history to merge
   *  against (`versions/edge-stale-bare`). */
  edgeVersionConflict: (current: Record<string, unknown>): Answer => ({
    kind: "json",
    status: 409,
    body: {
      error: {
        code: "version_conflict",
        message: "The edge has been modified since the version you read",
      },
      current,
    },
  }),
  ancestorUnavailable: (
    current: ConflictSnapshotBody,
    requestedVersion: number,
  ): Answer => ({
    kind: "json",
    status: 409,
    body: {
      error: {
        code: "ancestor_unavailable",
        message: "No snapshot is retained for the version named",
      },
      current,
      requested_version: requestedVersion,
    },
  }),
  /** `POST /items/lookup`, answering the items the keys it named hold. */
  lookup: (items: Array<Record<string, unknown>>): Answer => ({
    kind: "json",
    status: 200,
    body: { data: items, tombstones: [] },
  }),
  /** `POST /items/titles`, one result for each name in the order asked. */
  titles: (
    results: Array<{
      name: string;
      items: Array<{
        id: string;
        type: string;
        title: string;
        has_blob: boolean;
      }>;
      more: boolean;
    }>,
  ): Answer => ({ kind: "json", status: 200, body: { data: results } }),
  unauthorized: (): Answer =>
    refusal(401, "unauthorized", "Invalid or missing credential"),
  forbidden: (code: string): Answer =>
    refusal(403, code, "The credential does not reach this"),
  validation: (code: string, message: string): Answer =>
    refusal(400, code, message),
  keyReused: (): Answer =>
    refusal(
      422,
      "idempotency_key_reused",
      "This key was answered for a different request",
    ),
  serverFault: (): Answer =>
    refusal(500, "internal_error", "Something went wrong"),
  rateLimited: (): Answer => ({
    kind: "json",
    status: 429,
    headers: { "retry-after": "2" },
    body: { error: { code: "rate_limited", message: "Too many requests" } },
  }),
  dropped: (): Answer => ({ kind: "drop" }),
} as const;

/**
 * The answers the write doors that are not about an item's fields give.
 *
 * None of them carries an `item`. A device that read every `2xx` against the
 * item shape would take a tag write, an edge, an extension and a delete — every one of which the server
 * had already done — as an answer it could not read, count a refusal, and
 * kill the write on the fifth pass. Scripting them as items is what hid
 * exactly that, so these exist to be scripted instead.
 */
export const writeAnswers = {
  /** Every tag door: the item's tags, whole. */
  tags: (tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: { tags },
  }),
  /** Both extension doors: the namespaces, whole. */
  extensions: (namespaces: Record<string, unknown> = {}): Answer => ({
    kind: "json",
    status: 200,
    body: {
      data: Object.entries(namespaces).map(([namespace, document]) => ({
        namespace,
        document,
      })),
    },
  }),
  /** `DELETE /items/{id}` and `DELETE /edges/{id}`. */
  ok: (): Answer => ({ kind: "json", status: 200, body: { ok: true } }),
  /** `POST /blobs`: the name the server gives the bytes it was sent. */
  uploaded: (hash: string, mimeType: string, size: number): Answer => ({
    kind: "json",
    status: 201,
    body: { hash, mime_type: mimeType, size_bytes: size },
  }),
  /** `GET /blobs/{hash}/url`: a link to the bytes, and its lifetime. */
  link: (url: string): Answer => ({
    kind: "json",
    status: 200,
    body: { url, ttl_seconds: 3600 },
  }),
  /** `POST /edges`, which answers `201`, and `PATCH /edges/{id}`, which
   *  answers `200`. */
  edge: (edge: WireEdgeOptions, status: 200 | 201 = 201): Answer => ({
    kind: "json",
    status,
    body: { edge: wireEdge(edge) },
  }),
  /** `POST /edges` naming the id of an edge the server holds between the
   *  same two items under the same type: a repeat, answered with the edge as
   *  it stands and nothing written. */
  edgeRepeated: (edge: WireEdgeOptions): Answer => ({
    kind: "json",
    status: 200,
    body: { edge: wireEdge(edge), acknowledged: true },
  }),
};
