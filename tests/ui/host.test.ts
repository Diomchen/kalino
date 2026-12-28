// The window's one way to the app that holds it, window.kalino: the user's lines, what the window sends, what the core
// shows.
import { afterEach, describe, expect, it } from "vitest";
import type * as P from "../../client/ui/src/gen/protocol";
import { lang, listen, send, tr, type Host } from "../../client/ui/src/host";

function put(host: Partial<Host>): void {
  (globalThis as { kalino?: unknown }).kalino = { lang: "en", texts: {}, send() {}, on() {}, ...host };
}

afterEach(() => {
  delete (globalThis as { kalino?: unknown }).kalino;
});

describe("the host", () => {
  it("gives the lines in English, their names filled in, with no app around the window", () => {
    expect(lang()).toBe("en");
    expect(tr("Model: {name}", { name: "DeepSeek" })).toBe("Model: DeepSeek");
    expect(() => send({ kind: "stop" })).not.toThrow();
  });

  it("gives a line in the user's language where the app has it, and English where not", () => {
    put({ lang: "xx", texts: { "Model: {name}": "{name}: MODEL" } });
    expect(lang()).toBe("xx");
    expect(tr("Model: {name}", { name: "DeepSeek" })).toBe("DeepSeek: MODEL");
    expect(tr("Model")).toBe("Model");
    expect(tr("constructor")).toBe("constructor");
    expect(tr("Shortcut: {keys}", { keys: "$& $1 {keys}" })).toBe("Shortcut: $& $1 {keys}");
  });

  it("passes what the window sends to the app, and what the core shows to the window", () => {
    const sent: unknown[] = [];
    let handler: ((m: P.Show) => void) | undefined;
    put({ send: (e) => sent.push(e), on: (h) => (handler = h) });
    send({ kind: "say", text: "open the calculator" });
    const got: P.Show[] = [];
    listen((m) => got.push(m));
    handler?.({ caption: "open the" });
    expect(sent).toEqual([{ kind: "say", text: "open the calculator" }]);
    expect(got).toEqual([{ caption: "open the" }]);
  });
});
