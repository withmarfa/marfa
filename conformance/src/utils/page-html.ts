const ENTITIES: Record<string, string> = {
  "&amp;": "&",
  "&lt;": "<",
  "&gt;": ">",
  "&quot;": '"',
  "&#39;": "'",
};

function decode(text: string): string {
  return text.replace(/&(?:amp|lt|gt|quot|#39);/g, (e) => ENTITIES[e] ?? e);
}

export function visibleText(html: string): string {
  return decode(
    html
      .replace(/<(script|style|noscript)\b[\s\S]*?<\/\1>/gi, " ")
      .replace(/<\/?(?:a|b|i|em|strong|code|span|kbd|small)\b[^>]*>/gi, "")
      .replace(/<[^>]*>/g, " "),
  )
    .replace(/\s+/g, " ")
    .trim();
}

/** The page's text, one entry for each block element's own words. */
export function visibleLines(html: string): string[] {
  return html
    .replace(/<(script|style|noscript|head)\b[\s\S]*?<\/\1>/gi, " ")
    .replace(/\s+/g, " ")
    .replace(/<\/?(?:a|b|i|bdi|em|strong|code|span|kbd|small)\b[^>]*>/gi, "")
    .split(/<[^>]*>/)
    .map((line) => decode(line).trim())
    .filter((line) => line !== "");
}

/** The lines of the page that mark an app, the ones that hold its name left out. */
export function appMarks(html: string, name: string): string[] {
  return visibleLines(html).filter(
    (line) => /verified/i.test(line) && !line.includes(name),
  );
}

export interface PageField {
  tag: string;
  name: string;
  type: string | undefined;
  value: string | undefined;
}

export function pageFields(html: string): PageField[] {
  const fields: PageField[] = [];
  for (const tag of html.matchAll(
    /<(input|select|textarea)\b((?:[^>"']|"[^"]*"|'[^']*')*)>/gi,
  )) {
    const attributes = new Map<string, string>();
    for (const [, key, value] of (tag[2] ?? "").matchAll(
      /([^\s=/>]+)(?:="([^"]*)")?/g,
    ))
      if (key !== undefined)
        attributes.set(key.toLowerCase(), decode(value ?? ""));
    const name = attributes.get("name");
    if (name === undefined) continue;
    fields.push({
      tag: (tag[1] ?? "").toLowerCase(),
      name,
      type: attributes.get("type"),
      value: attributes.get("value"),
    });
  }
  return fields;
}

export function pageField(html: string, name: string): PageField | undefined {
  return pageFields(html).find((field) => field.name === name);
}

export function describedWords(html: string, fieldId: string): string[] {
  const field = new RegExp(`<input\\b[^>]*\\sid="${fieldId}"[^>]*>`, "i").exec(
    html,
  )?.[0];
  const ids = /\saria-describedby="([^"]*)"/i.exec(field ?? "")?.[1] ?? "";
  return ids
    .split(/\s+/)
    .filter((id) => id !== "")
    .map((id) => {
      const element = new RegExp(
        `<(\\w+)\\b[^>]*\\sid="${id}"[^>]*>([\\s\\S]*?)</\\1>`,
        "i",
      ).exec(html);
      return visibleText(element?.[2] ?? "");
    });
}

export function markedInvalid(html: string, fieldId: string): boolean {
  const field = new RegExp(`<input\\b[^>]*\\sid="${fieldId}"[^>]*>`, "i").exec(
    html,
  )?.[0];
  return /\saria-invalid="true"/i.test(field ?? "");
}
