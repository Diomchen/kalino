// The window's tests (client/ui; npm test there runs them): Vitest with the window's own build settings, each test on a
// page of its own (happy-dom). The tests have no packages of their own: what they import comes from the window's.
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import ui from "../../client/ui/vite.config.ts";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "client", "ui");

const packagesFromTheWindow = {
  name: "packages-from-the-window",
  enforce: "pre" as const,
  resolveId(this: { resolve: Function }, source: string, importer?: string, options?: object) {
    if (!importer?.startsWith(here) || /^[./\0]/.test(source) || source.includes(":")) {
      return null;
    }
    return this.resolve(source, join(root, "package.json"), { ...options, skipSelf: true });
  },
};

export default {
  ...ui,
  root,
  plugins: [...(ui.plugins ?? []), packagesFromTheWindow],
  resolve: { conditions: ["browser"] },                // Svelte's own build for a page
  test: { dir: here, include: ["*.test.ts"], environment: "happy-dom" },
};
