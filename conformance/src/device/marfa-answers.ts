import type { Answer, RecordedRequest, SseFrame } from "./scripted-server.js";
import { edgeFingerprint, itemFingerprint } from "../utils/fingerprint.js";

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
  last_activity_at?: string;
  trashed_at?: string | null;
  restored_at?: string | null;
  read_only?: boolean | null;
  read_only_reason?: string | null;
  web_url?: string;
  app_url?: string;
  edges?: Record<string, unknown>;
}

const EPOCH = "2026-09-18T00:00:00.000Z";

export const SERVED_SOURCE = "device-fixtures";

export function wireItem(options: WireItemOptions): Record<string, unknown> {
  const at = options.occurred_at ?? EPOCH;
  const type = options.type ?? "core.note";
  const properties = options.properties ?? {
    title: options.id,
    body: `body of ${options.id}`,
  };
  const tier = options.tier ?? "library";
  const sourceId = options.source_id ?? null;
  return {
    id: options.id,
    type,
    properties,
    state: options.state ?? "active",
    tier,
    version: options.version ?? 1,
    fingerprint: itemFingerprint({
      type,
      tier,
      occurred_at: at,
      source_id: sourceId,
      properties,
    }),
    schema_version: 1,
    source: options.source ?? SERVED_SOURCE,
    ...(options.source_id === undefined || options.source_id === null
      ? {}
      : { source_id: options.source_id }),
    occurred_at: at,
    created_at: options.created_at ?? at,
    updated_at: options.updated_at ?? at,
    last_activity_at: options.last_activity_at ?? options.updated_at ?? at,
    trashed_at: options.trashed_at ?? null,
    restored_at: options.restored_at ?? null,
    ...(options.state === "trashed" ? { trashed_by_server: false } : {}),
    ...(options.read_only === null
      ? {}
      : { read_only: options.read_only ?? false }),
    read_only_reason: options.read_only_reason ?? null,
    web_url: options.web_url ?? `https://marfa.example/i/${options.id}`,
    app_url: options.app_url ?? `marfa://instance/${options.id}`,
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

export function wireEdge(options: WireEdgeOptions): Record<string, unknown> {
  const edgeType = options.edge_type ?? "references";
  const properties = options.properties ?? {};
  return {
    id: options.id,
    from_id: options.from_id,
    to_id: options.to_id,
    edge_type: edgeType,
    properties,
    created_at: options.created_at ?? EPOCH,
    updated_at: options.updated_at ?? options.created_at ?? EPOCH,
    version: options.version ?? 1,
    fingerprint: edgeFingerprint({
      edge_type: edgeType,
      from_id: options.from_id,
      to_id: options.to_id,
      properties,
    }),
  };
}

export function withMetadata(
  item: Record<string, unknown>,
  tags: string[] = [],
  extensions: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    item,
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
    titleField?: string | null;
    bodyField?: string;
    nameFromBody?: boolean;
    icon?: string;
    plural?: string;
    fields?: Record<string, unknown>;
    tables?: Record<string, unknown>;
    mergePolicy?: { fields: Record<string, string>; default: string };
    retentionPolicy?: Record<string, unknown>;
    provenance?: Record<string, unknown>;
    creatable?: boolean;
    revision?: string;
  } = {},
): Record<string, unknown> {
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

export const SCRIPTED_TYPES: ReadonlyArray<Record<string, unknown>> = [
  wireType("core.note", {
    plural: "Notes",
    bodyField: "body",
    icon: "lucide:sticky-note",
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

export function snapshotType(id = "user.snapshot"): Record<string, unknown> {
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

export function scriptedType(id: string): Record<string, unknown> {
  const found = SCRIPTED_TYPES.find((row) => row.id === id);
  if (found === undefined) {
    throw new Error(
      `no scripted type ${id}: a comparison against it would be against nothing`,
    );
  }
  return found;
}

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

export function typeCatalog(
  registered: ReadonlyArray<Record<string, unknown>> = [],
): Answer {
  return {
    kind: "json",
    status: 200,
    body: { data: [...SCRIPTED_TYPES, ...registered], next_cursor: null },
  };
}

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
    cascade_on_delete: "with-hosts",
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

/** A stand-in for the fingerprint the server gives the event at `id`, the same for one id across every scripted answer. */
export function scriptedFingerprint(id: string): string {
  return id.padStart(32, "0");
}

/** Marks a stream's markers as `events/fingerprint-marker` and `events/resume-checked` do for a request that sends `X-Marfa-Cursor-Fingerprint`; a marker a fixture wrote its own members on is left as it is. */
export function resumeMarked(
  request: RecordedRequest,
): (frame: SseFrame) => SseFrame {
  const sent = request.headers["x-marfa-cursor-fingerprint"];
  if (request.pathname !== "/events" || sent === undefined)
    return (frame) => frame;
  let unchecked = request.headers["last-event-id"] !== undefined;
  return (frame) => {
    const data = frame.data;
    if (data === null || typeof data !== "object") return frame;
    const payload = data as Record<string, unknown>;
    if (
      (payload.event_type !== "stream_cursor" &&
        payload.event_type !== "stream_live") ||
      "cursor_fingerprint" in payload
    )
      return frame;
    const cursor = typeof payload.cursor === "string" ? payload.cursor : null;
    const marked: Record<string, unknown> = {
      ...payload,
      cursor_fingerprint:
        cursor === null || cursor === "0" ? null : scriptedFingerprint(cursor),
    };
    if (payload.event_type === "stream_cursor" && unchecked) {
      unchecked = false;
      marked.resume_checked = sent !== "none";
    }
    return { ...frame, data: marked };
  };
}

export function streamCursor(cursor: string): SseFrame {
  return {
    event: "stream_cursor",
    data: { event_type: "stream_cursor", cursor },
  };
}

export function streamLive(cursor: string | null): SseFrame {
  return { event: "stream_live", data: { event_type: "stream_live", cursor } };
}

export function itemEvent(
  id: string,
  kind: string,
  item: Record<string, unknown>,
  options: { tags?: string[] } = {},
): SseFrame {
  const { edges: _hydrated, ...stored } = item;
  return {
    id,
    event: kind,
    data: {
      event_type: kind,
      ...withMetadata(stored, options.tags ?? []),
      event_fingerprint: scriptedFingerprint(id),
    },
  };
}

export function edgeEvent(
  id: string,
  kind: string,
  edge: Record<string, unknown>,
): SseFrame {
  return {
    id,
    event: kind,
    data: {
      event_type: kind,
      edge,
      event_fingerprint: scriptedFingerprint(id),
    },
  };
}

export function catchupTooOld(
  minRetainedId: string,
  requested: string,
): SseFrame {
  return {
    event: "catchup_too_old",
    data: {
      event_type: "catchup_too_old",
      min_retained_id: minRetainedId,
      requested,
    },
  };
}

export const SCRIPTED_INSTANCE = "00000000-0000-7000-8000-000000000000";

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

export function headRead(cursor: string): Answer {
  return { kind: "sse", frames: [connected, streamCursor(cursor)] };
}

export function replay(head: string, frames: SseFrame[]): Answer {
  return { kind: "sse", frames: [connected, streamCursor(head), ...frames] };
}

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

export interface ConflictSnapshotBody {
  id: string;
  version: number;
  properties: Record<string, unknown>;
  tier: "library" | "feed";
  occurred_at: string;
  source_id: string | null;
  type: string;
}

/** A snapshot as a `409` answers it, with the fingerprint of its content. */
function fingerprinted(
  snapshot: ConflictSnapshotBody,
): ConflictSnapshotBody & { fingerprint: string } {
  return { ...snapshot, fingerprint: itemFingerprint(snapshot) };
}

export const answers = {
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
    body: withMetadata(item, tags),
  }),
  updated: (item: Record<string, unknown>, tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: withMetadata(item, tags),
  }),
  upserted: (item: Record<string, unknown>, tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: withMetadata(item, tags),
  }),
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
        errors: [
          {
            path: "/id",
            message:
              "Names another item than the one source and source_id resolve to.",
          },
        ],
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
      current: fingerprinted(current),
      ancestor: fingerprinted(ancestor),
      conflicting_fields: conflictingFields,
      merge_policy: mergePolicy,
    },
  }),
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
      current: fingerprinted(current),
    },
  }),
  edgeDuplicate: (
    edge: { from_id: string; to_id: string; edge_type: string },
    logHead: string,
  ): Answer =>
    refusal(
      400,
      "edge_constraint_violation",
      `Edge "${edge.edge_type}" already exists between these items`,
      { ...edge, constraint: "duplicate", log_head: logHead },
    ),
  edgeCardinality: (
    edge: { to_id: string; edge_type: string },
    logHead: string,
  ): Answer =>
    refusal(
      400,
      "edge_constraint_violation",
      `Edge "${edge.edge_type}" is one-to-many on the to side; the to item already has an inbound edge of this type`,
      { ...edge, constraint: "cardinality", log_head: logHead },
    ),
  edgePermissionDenied: (edgeType: string): Answer =>
    refusal(
      403,
      "edge_type_not_permitted",
      `Missing edge.${edgeType}:write permission`,
      { edge_type: edgeType, required: "write" },
    ),
  edgeChangesNothing: (): Answer =>
    refusal(
      400,
      "missing_required_field",
      "properties is required where no end moves",
      {
        field: "properties",
        errors: [
          { path: "/properties", message: "Required where no end moves." },
        ],
      },
    ),
  itemNotFound: (): Answer => refusal(404, "item_not_found", "Item not found"),
  itemInTheBin: (): Answer =>
    refusal(
      404,
      "item_not_found",
      "This item is in the trash. Read it with state=trashed, or restore it.",
      { trashed: true },
    ),
  edgeEndNotFound: (end: "from" | "to", id: string): Answer =>
    refusal(404, "item_not_found", `Edge ${end} item not found: ${id}`),
  edgeMoveRefused: (field: "from_id" | "to_id", message: string): Answer =>
    refusal(400, "validation_error", message, {
      errors: [{ path: `/${field}`, message }],
    }),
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
      current: fingerprinted(current),
      requested_version: requestedVersion,
    },
  }),
  lookup: (items: Array<Record<string, unknown>>): Answer => ({
    kind: "json",
    status: 200,
    body: { data: items, tombstones: [] },
  }),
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
  rateLimited: (seconds = 2): Answer => ({
    kind: "json",
    status: 429,
    headers: { "retry-after": String(seconds) },
    body: { error: { code: "rate_limited", message: "Too many requests" } },
  }),
  dropped: (): Answer => ({ kind: "drop" }),
} as const;

export const writeAnswers = {
  tags: (tags: string[] = []): Answer => ({
    kind: "json",
    status: 200,
    body: { tags },
  }),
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
  ok: (): Answer => ({ kind: "json", status: 200, body: { ok: true } }),
  uploaded: (hash: string, mimeType: string, size: number): Answer => ({
    kind: "json",
    status: 201,
    body: { hash, mime_type: mimeType, size_bytes: size },
  }),
  link: (url: string): Answer => ({
    kind: "json",
    status: 200,
    body: { url, ttl_seconds: 3600 },
  }),
  edge: (edge: WireEdgeOptions, status: 200 | 201 = 201): Answer => ({
    kind: "json",
    status,
    body: { edge: wireEdge(edge) },
  }),
  edgeRepeated: (edge: WireEdgeOptions): Answer => ({
    kind: "json",
    status: 200,
    body: { edge: wireEdge(edge), acknowledged: true },
  }),
};
