// openapi-typescript types `format: binary` as `string`, so a request body of
// that format is retyped as the bytes `fetch` sends as they are.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import openapiTS, { astToString, COMMENT_HEADER } from "openapi-typescript";
import ts from "typescript";

const source = new URL("../../../openapi.json", import.meta.url);
const generated = (name: string) =>
  fileURLToPath(new URL(`../src/generated/${name}`, import.meta.url));

const BYTES = ts.factory.createUnionTypeNode(
  ["Blob", "ArrayBuffer", "ArrayBufferView", "ReadableStream<Uint8Array>"].map(
    (name) => ts.factory.createTypeReferenceNode(name),
  ),
);

// CI empties the folder first, to catch a file no generator writes.
mkdirSync(fileURLToPath(new URL("../src/generated/", import.meta.url)), {
  recursive: true,
});

// A property with a `default` that the schema does not require stays optional,
// on a request and on a response alike: the document says it may be absent.
const ast = await openapiTS(source, {
  defaultNonNullable: false,
  transform(schema, { path }) {
    if (schema.format === "binary" && path?.includes("/requestBody/")) {
      return BYTES;
    }
    return undefined;
  },
});
writeFileSync(generated("schema.ts"), `${COMMENT_HEADER}${astToString(ast)}`);

interface Operation {
  requestBody?: {
    content?: Record<string, { schema?: { format?: string } }>;
  };
}
const document = JSON.parse(readFileSync(source, "utf8")) as {
  paths: Record<string, Record<string, Operation>>;
};
const declared: Record<string, string> = {};
for (const [path, operations] of Object.entries(document.paths)) {
  for (const [method, operation] of Object.entries(operations)) {
    const content = operation.requestBody?.content ?? {};
    const binary = Object.entries(content).find(
      ([, media]) => media.schema?.format === "binary",
    );
    if (binary) declared[`${method.toUpperCase()} ${path}`] = binary[0];
  }
}
writeFileSync(
  generated("byte-bodies.ts"),
  `// Generated from openapi.json by scripts/generate-schema.ts — do not edit.\n\n/** The media type each door that takes raw bytes declares, by method and path. */\nexport const BYTE_BODIES: Readonly<Record<string, string>> = ${JSON.stringify(declared, null, 2)};\n`,
);
