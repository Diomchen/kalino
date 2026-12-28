// window.kalino, the host's side of what a window knows of its host (README.md). The app that holds the window runs
// this file in the page before anything of the page's own, as a function called with what it gives the page:
//
//     (<this file>)({"lang": "zh", "texts": {"Done": "完成", ...}});
//
// lang is the language the core speaks to the user in, texts its lines keyed by their English. send(event) posts the
// event as JSON text through the app's own channel: the Mac's web view takes it under the name kalino
// (webkit.messageHandlers.kalino), the web view of Linux and Windows through window.ipc. on(handler) gives the handler
// every message from then on, in order; the messages that came before the page's first handler wait for it, and go to
// the handlers the page gives in the same turn before any later message. The app hands the page its messages, the
// core's and its own, by calling window.__kalinoShow with an array of them.
(given) => {
  const handlers = [];
  let waiting = [];
  let flushing = false;
  const hand = (m) => {
    for (const h of handlers) {
      try { h(m); } catch (e) { console.error(e); }
    }
  };
  const flush = () => {
    flushing = false;
    const ms = waiting;
    waiting = [];
    ms.forEach(hand);
  };
  const show = (ms) => {
    if (handlers.length === 0 || flushing) {
      waiting.push(...ms);
    } else {
      ms.forEach(hand);
    }
  };
  const post = (text) => {
    const mac = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.kalino;
    if (mac) {
      mac.postMessage(text);
    } else {
      window.ipc.postMessage(text);
    }
  };
  window.kalino = {
    lang: given.lang,
    texts: given.texts,
    send: (event) => post(JSON.stringify(event)),
    on: (h) => {
      handlers.push(h);
      if (!flushing && waiting.length > 0) {
        flushing = true;
        queueMicrotask(flush);
      }
    },
  };
  Object.defineProperty(window, "__kalinoShow", { value: show });
}
