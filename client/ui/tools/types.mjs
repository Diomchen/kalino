// Writes src/gen/protocol.ts: the TypeScript types of every message, made from protocol/schema.json, their one
// definition. Run before checking, building, testing and the dev server (package.json); never edited by hand.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { compile } from "json-schema-to-typescript";

const schema = JSON.parse(readFileSync(new URL("../../../protocol/schema.json", import.meta.url), "utf8"));
const out = new URL("../src/gen/protocol.ts", import.meta.url);

const types = await compile(schema, "Messages", {
  bannerComment: "/* Made from protocol/schema.json by tools/types.mjs: change the schema, not this file. */",
  unreachableDefinitions: true,
  additionalProperties: false,
  strictIndexSignatures: true,
});
mkdirSync(new URL(".", out), { recursive: true });
writeFileSync(out, types);
