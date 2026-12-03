const ENTITIES: Record<string, string> = {
  "&amp;": "&",
  "&lt;": "<",
  "&gt;": ">",
  "&quot;": '"',
};

export function decodeEntities(text: string): string {
  return text.replace(
    /&(?:#(\d+)|amp|lt|gt|quot);/g,
    (m, code: string | undefined) =>
      code === undefined
        ? (ENTITIES[m] ?? m)
        : String.fromCodePoint(Number(code)),
  );
}

export function visibleText(html: string): string {
  return decodeEntities(
    html
      .replace(/<(script|style|noscript)[\s\S]*?<\/\1>/gi, " ")
      .replace(/<[^>]+>/g, " "),
  )
    .replace(/\s+/g, " ")
    .trim();
}

function attributes(tag: string): Record<string, string> {
  const out: Record<string, string> = {};
  const inner = tag.replace(/^<[a-z0-9-]+/i, "").replace(/\/?>$/, "");
  for (const m of inner.matchAll(/([a-z][\w:-]*)(?:="([^"]*)")?/gi)) {
    out[m[1]!.toLowerCase()] = decodeEntities(m[2] ?? "");
  }
  return out;
}

export interface OptionRead {
  value: string;
  label: string;
  selected: boolean;
}

export interface ControlRead {
  tag: "select" | "input" | "button";
  type: string;
  name: string;
  value: string;
  role?: string;
  label?: string;
  describedby?: string;
  id?: string;
  checked: boolean;
  disabled: boolean;
  options: OptionRead[];
}

export function readControls(html: string): ControlRead[] {
  const controls: ControlRead[] = [];
  const pattern =
    /<select\b[^>]*>[\s\S]*?<\/select>|<input\b[^>]*>|<button\b[^>]*>[\s\S]*?<\/button>/gi;
  for (const match of html.matchAll(pattern)) {
    const source = match[0];
    const open = /^<[a-z]+\b[^>]*>/i.exec(source)?.[0] ?? source;
    const a = attributes(open);
    if (/^<select/i.test(source)) {
      const options: OptionRead[] = [];
      for (const o of source.matchAll(
        /<option\b([^>]*)>([\s\S]*?)<\/option>/gi,
      )) {
        const oa = attributes(`<option ${o[1] ?? ""}>`);
        options.push({
          value: oa.value ?? "",
          label: visibleText(o[2] ?? ""),
          selected: "selected" in oa,
        });
      }
      controls.push({
        tag: "select",
        type: "select",
        name: a.name ?? "",
        value:
          options.find((o) => o.selected)?.value ?? options[0]?.value ?? "",
        label: a["aria-label"],
        describedby: a["aria-describedby"],
        id: a.id,
        checked: false,
        disabled: "disabled" in a,
        options,
      });
    } else if (/^<input/i.test(source)) {
      controls.push({
        tag: "input",
        type: a.type ?? "text",
        name: a.name ?? "",
        value: a.value ?? "",
        role: a.role,
        label: a["aria-label"],
        describedby: a["aria-describedby"],
        id: a.id,
        checked: "checked" in a,
        disabled: "disabled" in a,
        options: [],
      });
    } else {
      controls.push({
        tag: "button",
        type: a.type ?? "submit",
        name: a.name ?? "",
        value: a.value ?? "",
        label: visibleText(source),
        id: a.id,
        checked: false,
        disabled: "disabled" in a,
        options: [],
      });
    }
  }
  return controls;
}

export function defaultSubmission(html: string, name: string): string[] {
  const out: string[] = [];
  for (const c of readControls(html)) {
    if (c.name !== name || c.disabled || c.tag === "button") continue;
    if (c.tag === "select") {
      if (c.value !== "") out.push(c.value);
    } else if (c.type === "hidden") {
      out.push(c.value);
    } else if ((c.type === "checkbox" || c.type === "radio") && c.checked) {
      out.push(c.value);
    }
  }
  return out;
}

export function offeredValues(html: string, name: string): string[] {
  const out: string[] = [];
  for (const c of readControls(html)) {
    if (c.name !== name || c.tag === "button") continue;
    if (c.tag === "select") out.push(...c.options.map((o) => o.value));
    else out.push(c.value);
  }
  return [...new Set(out.filter((v) => v !== ""))];
}

export function heldOn(html: string): string {
  return defaultSubmission(html, "held")[0] ?? "";
}

export function everythingOffered(html: string): [string, string][] {
  return [
    ["held", heldOn(html)],
    ...offeredValues(html, "scopes").map((v): [string, string] => [
      "scopes",
      v,
    ]),
    ...defaultSubmission(html, "admin").map((v): [string, string] => [
      "admin",
      v,
    ]),
  ];
}

export type TypeRow = "*" | "content";

export const chooseTypes = (row: TypeRow) => `choose-types:${row}`;

export const typesField = (row: TypeRow) => `types:${row}`;

export function typesUnder(
  row: TypeRow,
  values: readonly string[],
): [string, string][] {
  return values.map((value) => [typesField(row), value]);
}

export function asDrawn(html: string): [string, string][] {
  return [
    "held",
    "scopes",
    typesField("*"),
    typesField("content"),
    "admin",
    "powers",
  ].flatMap((name) =>
    defaultSubmission(html, name).map((v): [string, string] => [name, v]),
  );
}

export interface RowRead {
  control: ControlRead;
  text: string;
}

export function readRows(html: string): RowRead[] {
  const rows: RowRead[] = [];
  const pattern =
    /<select\b[^>]*>[\s\S]*?<\/select>|<input\b[^>]*>|<button\b[^>]*>[\s\S]*?<\/button>/gi;
  let from = 0;
  for (const match of html.matchAll(pattern)) {
    const control = readControls(match[0])[0];
    const end = (match.index ?? 0) + match[0].length;
    if (
      control &&
      control.type !== "hidden" &&
      control.type !== "password" &&
      control.tag !== "button"
    ) {
      rows.push({
        control,
        text: visibleText(html.slice(from, match.index ?? 0)),
      });
    }
    from = end;
  }
  return rows;
}
