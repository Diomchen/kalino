# Kalino's window

The one window every Kalino app shows: the conversation, the settings, and the guide through the first start. It is written in Svelte 5 and TypeScript and
built with Vite into three static files, `index.html`, `kalino.js` and `kalino.css`, which an app loads from its own
folder. It uses no network and no fonts of its own.

The window knows nothing of where it runs. The app that holds it puts one object in the page before the window's
script runs, `window.kalino`, with the user's language (`lang`), that language's lines keyed by their English
(`texts`), `send(event)` and `on(handler)`. The messages are defined once, in
[protocol/schema.json](../../protocol/schema.json); the window's types are made from it before each run
(`src/gen/`, never edited by hand).

## Install

Node 22.12 or later, then:

```
npm ci
```

## Build

```
npm run build
```

This makes the types, checks the code (`svelte-check`), builds `dist/` and checks the build: the three files, nothing
loaded from elsewhere, under 60 KB gzipped in all.

## Test

```
npm test
```

## See it in a browser

```
npm run dev
```

The dev server puts a stand-in host in the page (`dev/host.ts`, never in the build). It plays the samples in
[protocol/samples](../../protocol/samples) to the window as a core would show them, answers what the window sends, and
checks each event against the schema; the browser's console shows what was sent.
