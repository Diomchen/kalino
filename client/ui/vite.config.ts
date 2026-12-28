// How the window is built and served. The build is the files an app loads from its own folder, by file URL too:
// index.html, kalino.js (a plain script run once the page is read: no module, nothing asked across origins) and
// kalino.css; and beside them host.js, protocol/host.js as it is, which the app runs in the page before them to make
// window.kalino. The dev server puts a stand-in host in the page before the window's own script (dev/host.ts), which
// plays protocol/samples to it.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig, type Plugin } from "vite";

const here = fileURLToPath(new URL(".", import.meta.url));
const protocol = fileURLToPath(new URL("../../protocol/", import.meta.url));

/** The dev server's page: the stand-in host first. */
function standIn(): Plugin {
  return {
    name: "kalino-stand-in-host",
    apply: "serve",
    transformIndexHtml: () => [{ tag: "script", attrs: { type: "module", src: "/dev/host.ts" }, injectTo: "head" }],
  };
}

/** The built page: its script plain and deferred, nothing asked across origins (a file URL has none to answer). */
function plainScript(): Plugin {
  return {
    name: "kalino-plain-script",
    apply: "build",
    enforce: "post",
    transformIndexHtml: {
      order: "post",
      handler: (html) => html.replace(/<script type="module" crossorigin/g, "<script defer").replace(/ crossorigin/g, ""),
    },
  };
}

/** The host's script beside the page, as protocol/ has it: the Mac's app reads it from the page's folder. */
function hostScript(): Plugin {
  return {
    name: "kalino-host-script",
    apply: "build",
    generateBundle() {
      this.emitFile({ type: "asset", fileName: "host.js", source: readFileSync(`${protocol}host.js`, "utf8") });
    },
  };
}

export default defineConfig({
  base: "./",
  plugins: [svelte(), standIn(), plainScript(), hostScript()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    assetsDir: "",
    cssCodeSplit: false,
    modulePreload: false,
    rolldownOptions: {
      output: { format: "iife", entryFileNames: "kalino.js", assetFileNames: "kalino[extname]" },
    },
  },
  server: { fs: { allow: [here, protocol] } },
});
