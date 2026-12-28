// Checks the build: index.html, kalino.js and kalino.css, the page loading them from its own folder with nothing asked
// of the network or across origins; host.js beside them, protocol/host.js as it is; under 60 KB gzipped in all.
import { readdirSync, readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

const LIMIT = 60 * 1024;
const dist = new URL("../dist/", import.meta.url);
const files = readdirSync(dist).sort();
const wrong = [];

if (files.join(" ") !== "host.js index.html kalino.css kalino.js") {
  wrong.push(`the build is ${files.join(", ")}, not host.js, index.html, kalino.css and kalino.js`);
}
const read = (name) => readFileSync(new URL(name, dist), "utf8");
if (read("host.js") !== readFileSync(new URL("../../../protocol/host.js", import.meta.url), "utf8")) {
  wrong.push("host.js is not protocol/host.js as it is");
}
const html = read("index.html");
if (!html.includes('<script defer src="./kalino.js">') || !html.includes('<link rel="stylesheet" href="./kalino.css">')) {
  wrong.push("index.html does not load ./kalino.js deferred and ./kalino.css");
}
if (/type="module"|crossorigin|(?:src|href)="(?!\.\/kalino\.)/.test(html)) {
  wrong.push("index.html loads a module, asks across origins, or loads something else");
}
if (/\b(?:fetch|XMLHttpRequest|WebSocket|EventSource|sendBeacon)\b/.test(read("kalino.js"))) {
  wrong.push("kalino.js reaches for the network");
}
if (/@import|@font-face|url\(/.test(read("kalino.css"))) {
  wrong.push("kalino.css loads something");
}

let total = 0;
for (const name of files) {
  const bytes = readFileSync(new URL(name, dist));
  const zipped = gzipSync(bytes, { level: 9 }).length;
  total += zipped;
  console.log(`${name.padEnd(11)} ${String(bytes.length).padStart(7)} B, gzipped ${String(zipped).padStart(6)} B`);
}
console.log(`in all, gzipped: ${(total / 1024).toFixed(1)} KB of ${LIMIT / 1024} KB`);
if (total >= LIMIT) {
  wrong.push(`the build is ${total} B gzipped, over ${LIMIT}`);
}
if (wrong.length) {
  console.error(wrong.join("\n"));
  process.exit(1);
}
