// The user's talk in the window, against the cases every platform's conversation is tested against (data/transcript.json:
// the Mac's Swift Transcript and the agents' Rust transcript.rs).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { joined, Transcript } from "../../client/ui/src/transcript";

const cases = JSON.parse(readFileSync(join(import.meta.dirname, "..", "data", "transcript.json"), "utf8")) as {
  talk: { said: ([string, string] | null)[]; lines: string[] }[];
  joined: { parts: string[]; joined: string }[];
};

describe("the user's talk", () => {
  it("goes in the lines the shared cases say", () => {
    expect(cases.talk.length).toBeGreaterThanOrEqual(5);
    for (const c of cases.talk) {
      const t = new Transcript();
      const out: string[] = [];
      for (const piece of c.said) {
        if (piece === null) {
          t.broken();
          out.push("|");
          continue;
        }
        const heard = t.hear(piece[1], piece[0]);
        if (heard) {
          out.push(`${heard.last ? "=" : "+"} ${heard.text}`);
        }
      }
      expect(out, JSON.stringify(c.said)).toEqual(c.lines);
    }
  });

  it("joins pieces with a space only between Latin words", () => {
    expect(cases.joined.length).toBeGreaterThanOrEqual(5);
    for (const c of cases.joined) {
      expect(joined(c.parts)).toBe(c.joined);
    }
  });

  it("shows a piece that comes once, with no key, on its own", () => {
    const t = new Transcript();
    expect(t.hear("Open Mail", "")).toEqual({ text: "Open Mail", last: false });
    expect(t.hear("now", "")).toEqual({ text: "Open Mail now", last: true });
    expect(t.hear("", "")).toBeNull();
  });
});
