export function fixtureTitles(text: string, includeDescribe = false): string[] {
  return [
    ...text.matchAll(
      /(?:^|\s)(it|describe|it\.(?:skip|fails)|it\.(?:each|for)\([^)]*\)|(?:it|describe)\.(?:runIf|skipIf)\([^)]*\))\(\s*(?:"((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)')/g,
    ),
  ]
    .filter((m) => includeDescribe || !m[1].startsWith("describe"))
    .map((m) => (m[2] ?? m[3]).replace(/\\`/g, "`"));
}
