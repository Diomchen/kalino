// The first start's guide, from what the core and the app say (protocol/samples): when it is due, which step it shows,
// the permissions named as the Mac names them, and how far a voice model has come.
import { describe, expect, it } from "vitest";
import type * as P from "../../client/ui/src/gen/protocol";
import { due, PERMISSIONS, progress, step, type Setup } from "../../client/ui/src/guide";
import { sample, wrong } from "./protocol";

const ready = sample<P.Providers>("show-providers").providers;
const first: P.Status = { ...ready, use: "", name: "", models: [] };
const missing = sample<P.HostMessage>("app-permissions").host.permissions?.missing ?? [];
const running = sample<P.Download>("show-download-running").download;
const failed = sample<P.Download>("show-download-failed").download;
const done: P.Download["download"] = { ...running, done: running.total, state: "done" };

function setup(s: Partial<Setup>): Setup {
  return { status: ready, missing: [], downloads: [], ...s };
}

describe("the guide", () => {
  it("is due while no model is ready, a permission is missing or a voice model is still to come", () => {
    expect(due(setup({}))).toBe(false);
    expect(due(setup({ status: null, missing: null }))).toBe(false);                  // nothing said yet
    expect(due(setup({ status: first }))).toBe(true);
    expect(due(setup({ status: { ...ready, use: "claude" } }))).toBe(true);           // in use, not ready
    expect(due(setup({ missing }))).toBe(true);
    expect(due(setup({ downloads: [running] }))).toBe(true);
    expect(due(setup({ downloads: [failed] }))).toBe(true);
    expect(due(setup({ downloads: [done] }))).toBe(false);
  });

  it("shows the first step not done, in order, and done once all are", () => {
    expect(step(setup({ status: null, missing, downloads: [failed] }))).toBe("model");
    expect(step(setup({ status: first, missing, downloads: [failed] }))).toBe("model");
    expect(step(setup({ missing, downloads: [failed] }))).toBe("permissions");
    expect(step(setup({ downloads: [failed] }))).toBe("voice");
    expect(step(setup({ downloads: [done] }))).toBe("done");
    expect(step(setup({ missing: null }))).toBe("done");
  });

  it("names every permission the schema knows", () => {
    expect(wrong("permission", Object.keys(PERMISSIONS)[0])).toEqual([]);
    expect(Object.keys(PERMISSIONS).every((p) => !wrong("permission", p).length)).toBe(true);
    expect(Object.keys(PERMISSIONS).length).toBe(4);
    expect(PERMISSIONS.screen()).toEqual({ name: "Screen Recording" });
    expect(PERMISSIONS.microphone()).toEqual({ name: "Microphone" });
  });

  it("says how far a voice model has come, in megabytes", () => {
    expect(progress(running)).toEqual({ part: running.done / running.total, text: "300 / 938 MB" });
    expect(progress(done).part).toBe(1);
    expect(progress({ ...running, total: 0 })).toEqual({ part: 0, text: "300 MB" });
  });
});
