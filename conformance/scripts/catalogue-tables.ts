import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  CATALOGUES,
  CATALOGUE_CHAPTER,
  withTable,
} from "../src/utils/catalogue-tables.js";
import { catalogueTables } from "./catalogue-sources.js";

const tables = catalogueTables();

for (const name of CATALOGUES) {
  const chapter = fileURLToPath(
    new URL(`../spec/${CATALOGUE_CHAPTER[name]}`, import.meta.url),
  );
  writeFileSync(
    chapter,
    withTable(readFileSync(chapter, "utf8"), name, tables[name]),
  );
}
