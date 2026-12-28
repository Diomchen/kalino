// The window's one way to the app that holds it: window.kalino, put in by the app before this page's script runs. It
// gives the user's language and lines, takes what the user does (send: an event for the core or a host event for the
// app itself, which the app tells apart) and hands on what the core shows (on). Nothing else in the window knows where
// it runs.
import type * as P from "./gen/protocol";

/** What the app gives its window (protocol/README.md, what a window knows of its host). */
export interface Host {
  /** The user's language, the core's: "en", "zh". */
  lang: string;
  /** The product's lines in that language, each keyed by its English; none in English. */
  texts: Record<string, string>;
  send(e: P.Event | P.HostEvent): void;
  on(handler: (m: P.Show | P.HostMessage) => void): void;
}

declare global {
  interface Window {
    kalino?: Host;
  }
}

/** With no app around it (the page opened on its own): English, and nobody to tell or hear from. */
const alone: Host = { lang: "en", texts: {}, send() {}, on() {} };

function host(): Host {
  return (globalThis as { kalino?: Host }).kalino ?? alone;
}

/** The user's language. */
export function lang(): string {
  return host().lang;
}

/** A line in the user's language, its {names} filled in. Its English is its key; a line with no entry stays English. */
export function tr(line: string, values: Record<string, string> = {}): string {
  const texts = host().texts;
  let out = Object.hasOwn(texts, line) ? texts[line] : line;
  for (const [name, value] of Object.entries(values)) {
    out = out.split(`{${name}}`).join(value);
  }
  return out;
}

/** What the user did, to the app: it keeps a host event and puts an event in the core's inbox. */
export function send(e: P.Event | P.HostEvent): void {
  host().send(e);
}

/** Hand each message the core shows, and each the app tells its window, to `handler`, as it comes. */
export function listen(handler: (m: P.Show | P.HostMessage) => void): void {
  host().on(handler);
}
