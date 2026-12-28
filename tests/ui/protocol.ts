// The protocol as the window's tests read it: its samples by name, and what the schema finds wrong with a message.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import Ajv2020 from "ajv/dist/2020";

const protocol = join(import.meta.dirname, "..", "..", "protocol");
const schema = JSON.parse(readFileSync(join(protocol, "schema.json"), "utf8"));
const ajv = new Ajv2020({ allErrors: true });
const checks = new Map<string, ReturnType<typeof ajv.compile>>();

/** Every sample's name, as in protocol/samples (show-chat-user, event-use, ...). */
export const SAMPLES = readdirSync(join(protocol, "samples")).map((f) => f.replace(/\.json$/, "")).sort();

export function sample<T>(name: string): T {
  return JSON.parse(readFileSync(join(protocol, "samples", `${name}.json`), "utf8")) as T;
}

/** What the schema finds wrong with `value` as its definition `name` (event, hostEvent, show, ...): nothing when it is
 *  one. */
export function wrong(name: string, value: unknown): string[] {
  let check = checks.get(name);
  if (!check) {
    check = ajv.compile({ ...schema, $ref: `#/$defs/${name}` });
    checks.set(name, check);
  }
  return check(value) ? [] : (check.errors ?? []).map((e) => `${e.instancePath} ${e.message}`);
}

/** What the schema finds wrong with something a window sends: an event for the core, or a host event. */
export function unsendable(value: unknown): string[] {
  const asEvent = wrong("event", value);
  return asEvent.length && wrong("hostEvent", value).length ? asEvent : [];
}
