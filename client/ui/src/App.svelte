<!-- The window: its head, then the conversation (the view it opens with) with the box to type in under it, the settings,
     or the first start's guide. It takes what the core shows as it comes (a line of the conversation, how the run stands,
     the providers' status, a voice model's download) and what its app tells it (the view to show, the permissions still
     missing, whether the user is heard and by which keys, whether the core it started runs and its last lines), and
     Kalino's settings as the core keeps them. The guide opens by itself the first time something is still
     to set up, as those say, and stays until Later or its last step; from the settings it opens again while something
     is left. The caption is the app's to draw (at the bottom of the screen), as it was before this window. Two sizes: the
     small panel at the side of the screen, 360 wide, and the large window, as large as the app makes it; the settings
     open large, and the conversation goes back to the small panel where it came from it. -->
<script lang="ts">
  import type * as P from "./gen/protocol";
  import { Conversation as Lines, type Row } from "./conversation";
  import { due, type Transfer } from "./guide";
  import { listen, send } from "./host";
  import { active, standing } from "./look";
  import { signingIn } from "./settings";
  import Composer from "./Composer.svelte";
  import Conversation from "./Conversation.svelte";
  import Guide from "./Guide.svelte";
  import Header from "./Header.svelte";
  import Settings from "./Settings.svelte";

  let lines = new Lines();
  let rows: Row[] = $state.raw([]);
  let status: P.Status | null = $state.raw(null);
  let run: P.State | null = $state.raw(null);
  let userKey = $state("");                  // the user's latest utterance, by its key
  let keyAtState = $state("");               // and the one there was as the run's state came
  let missing: P.Permission[] | null = $state.raw(null);
  let downloads: Transfer[] = $state.raw([]);
  let listening = $state(false);
  let config: P.Item[] = $state.raw([]);
  let keys = $state("");
  let core: P.HostMessage["host"]["core"] | null = $state.raw(null);
  let view = $state<"conversation" | "settings">("conversation");
  let guide = $state<"unseen" | "open" | "closed">("unseen");
  let large = $state(false);

  const unfinished = $derived(due({ status, missing, downloads }));
  const shown = $derived(guide === "open" && view === "conversation" ? "guide" : view);

  listen((m) => {
    if ("chat" in m) {
      if (m.chat.who === "user") {
        userKey = m.chat.key ?? m.chat.text;
      }
      if (lines.add(m.chat)) {
        rows = lines.rows.slice();
      }
    } else if ("providers" in m) {
      const move = signingIn(status, m.providers);
      status = m.providers;
      if (move === "away") {
        send({ kind: "minimize" });
      } else if (move === "back") {
        send({ kind: "layout", as: large ? "window" : "panel" });
      }
    } else if ("state" in m) {
      run = m;
      keyAtState = userKey;
    } else if ("config" in m) {
      config = m.config;
    } else if ("download" in m) {
      const d = m.download;
      downloads = downloads.some((x) => x.id === d.id) ? downloads.map((x) => (x.id === d.id ? d : x)) : [...downloads, d];
    } else if ("host" in m) {
      const h = m.host;
      if (h.layout) {
        large = h.layout === "window";       // as the app shows it now (the page may load again in it)
      }
      if (h.view) {
        show(h.view);
      }
      missing = h.permissions?.missing ?? missing;
      listening = h.listening ?? listening;
      keys = h.keys ?? keys;
      core = h.core ?? core;
    }
    if (guide === "unseen" && unfinished) {
      guide = "open";
    }
  });

  /** Back into the guide, from the settings. */
  function finish() {
    guide = "open";
    show("conversation");
  }

  let enlarged = false;                    // made large for the settings, from the small panel

  /** A view: the settings in the large window, their two columns side by side, made large from the small panel for
   *  them; back in the conversation, small again where it was small before. */
  function show(next: "conversation" | "settings") {
    view = next;
    if (next === "settings" && !large) {
      enlarged = true;
      relayout();
    } else if (next === "conversation" && enlarged) {
      enlarged = false;
      if (large) {
        relayout();
      }
    }
  }

  /** The other size: the app docks the window at the side of the screen or makes it large, and the page lays itself out
   *  for it. */
  function relayout() {
    large = !large;
    send({ kind: "layout", as: large ? "window" : "panel" });
  }

  /** A new conversation: the core begins one, and the window shows it from its first line. */
  function begin() {
    send({ kind: "new" });
    lines = new Lines();
    rows = [];
  }

  let lastEscStopAt = 0;

  /** In-window Esc fallback when the Kalino window itself is focused (e.g. on GNOME Wayland without the Shell
   *  companion extension): stops an active run (and supports double-Esc within 0.5 s) without stealing Esc from
   *  native selects, dialogs, IME composition, or settings inputs. */
  function onkeydown(e: KeyboardEvent) {
    if (e.key !== "Escape" || e.defaultPrevented || e.repeat || e.isComposing || e.keyCode === 229) {
      return;
    }
    if (e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) {
      return;
    }
    const target = e.target as HTMLElement | null;
    if (target) {
      const tag = target.tagName;
      if (tag === "SELECT" || target.closest('dialog, [role="dialog"]')) {
        return;
      }
      if (shown !== "conversation" && tag === "INPUT") {
        return;
      }
    }
    const now = Date.now();
    if (!active(run) && now - lastEscStopAt >= 500) {
      return;
    }
    e.preventDefault();
    lastEscStopAt = now;
    send({ kind: "stop" });
  }
</script>

<svelte:window {onkeydown}/>

<div class={["window", { large }]}>
  <main class="panel">
    <Header state={standing(run, userKey !== keyAtState)} {core} settings={shown === "settings"} {large} {listening}
            onsettings={() => show(view === "settings" ? "conversation" : "settings")}
            onlisten={() => send({ kind: "listen", on: !listening })}
            onlayout={relayout} onhide={() => send({ kind: "hide" })}/>
    {#if shown === "settings"}
      <Settings {status} {core} {config} {keys} {unfinished} onguide={finish}/>
    {:else if shown === "guide"}
      <Guide {status} {missing} {downloads} onclose={() => (guide = "closed")}/>
    {:else}
      <Conversation {rows}/>
      <Composer onsay={(text) => send({ kind: "say", text })} onstop={() => send({ kind: "stop" })} onnew={begin}/>
    {/if}
  </main>
</div>

<style>
  .window {
    height: 100%;
    display: flex;
    justify-content: flex-end;
  }
  .panel {
    width: 100%;
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    border-radius: 12px;
    background: var(--paper);
  }
  .large .panel {
    width: 100%;
    --column: 760px;
  }
</style>
