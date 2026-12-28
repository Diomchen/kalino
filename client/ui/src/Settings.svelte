<!-- The settings: on top how things stand (the model in use, the ChatGPT account, the last word on what happened, each
     in its tone), and the way back into the first start's guide while something there is still to do; picking a model,
     which the core uses from the next request on (the language first, with Kalino's other general settings), with how deep it thinks and its fast mode where it has one; hearing
     the user all the time and the shortcut that starts and stops listening; where the records are kept, a folder the
     system's chooser changes (Kalino's own settings drawn as the core sends them, each set with configure); updating Kalino; the details of the core the app started (the last lines it printed,
     while it is not running); quitting Kalino; and the ways to connect a model, kind by kind, each provider with its
     fields. Soft grey cards with small grey titles; in the large window the ways to connect sit beside the rest. -->
<script lang="ts">
  import type * as P from "./gen/protocol";
  import { send, tr } from "./host";
  import { TONES } from "./look";
  import { atDefault, card, choose, configure, folderName, label, pick, shelves, shown, update } from "./settings";
  import Icon from "./Icon.svelte";
  import Popup from "./Popup.svelte";
  import Provider from "./Provider.svelte";

  let { status, core, config, keys, unfinished, onguide }: {
    status: P.Status | null;
    core: P.HostMessage["host"]["core"] | null;
    config: P.Item[];
    keys: string;
    unfinished: boolean;
    onguide: () => void;
  } = $props();
  let open = $state("");                       // the provider whose fields are shown

  const said = $derived(card(status));

  /** The settings the core sends for one part of the page: the general ones, with the model in use, the voice, the
   *  records. */
  const grouped = (group: P.Item["group"]) => config.filter((i) => i.group === group);

  const updating = $derived(update(status));
</script>

{#snippet setting(item: P.Item)}
  <div class="setting">
    {#if item.kind === "switch"}
      <button class="item" role="switch" aria-checked={item.value === true}
              onclick={() => send(configure(item, item.value !== true))}>
        <span class="grow">{item.title}</span>
        <span class={["switch", { on: item.value === true }]}></span>
      </button>
    {:else if item.kind === "choice"}
      <div class="item">
        <span class="grow">{item.title}</span>
        <Popup label={item.title} value={String(item.value)} choices={item.choices ?? []}
               names={(item.choices ?? []).map((c) => label(item, c))} onchange={(v) => send(configure(item, v))}/>
      </div>
    {:else}
      <div class="item">
        <span class="grow">{item.title}</span>
        {#if item.kind === "folder"}
          <span class="value" title={shown(item, keys)}>
            <Icon name="folder" size={14} color="var(--teal)"/>{folderName(shown(item, keys))}
          </span>
          {#if !atDefault(item)}
            <button class="push" onclick={() => send(configure(item, null))}>{tr("Default")}</button>
          {/if}
          <button class="push" onclick={() => send(choose(item))}>{tr("Change")}</button>
        {:else}
          <span class="value">{shown(item, keys)}</span>
        {/if}
      </div>
    {/if}
    {#if item.note}
      <div class="note">{item.note}</div>
    {/if}
  </div>
{/snippet}

<div class="settings">
  <div class="side">
    <section class="card">
      {#each said as s, i (i)}
        <div class={["said", { first: i === 0 }]}>
          <Icon name={TONES[s.tone].icon} color={TONES[s.tone].color} size={i === 0 ? 16 : 14}/>
          <span>{s.text}</span>
        </div>
      {/each}
    </section>
    {#if unfinished}
      <section class="list">
        <button class="item" onclick={onguide}>
          <Icon name="wait" color={TONES.wait.color} size={14}/>
          <span class="grow">{tr("Finish setup")}</span>
          <Icon name="chevron" size={12}/>
        </button>
      </section>
    {/if}
    {#if grouped("general").length}
      <section>
        <h2>{tr("General")}</h2>
        <div class="list general">
          {#each grouped("general") as item (item.name)}
            {@render setting(item)}
          {/each}
        </div>
      </section>
    {/if}
    {#if status}
      <section>
        <h2>{tr("Model")}</h2>
        <div class="list">
          {#each shelves(status) as shelf, i (i)}
            <div class="shelf">{shelf.title}</div>
            {#each shelf.models as m, j (j)}
              <button class={["item", "model", { on: m.on }]} aria-pressed={m.on} onclick={() => send(pick(m))}>
                <Icon name={m.on ? "ok" : "circle"} size={14}/>
                <span>{m.model}</span>
              </button>
            {/each}
          {:else}
            <div class="empty">{tr("No models available")}</div>
          {/each}
        </div>
        {#if grouped("model").length}
          <div class="list general tuning">
            {#each grouped("model") as item (item.name)}
              {@render setting(item)}
            {/each}
          </div>
        {/if}
      </section>
    {/if}
    {#each [["voice", tr("Voice")], ["records", tr("Storage")]] as [group, title] (group)}
      {#if grouped(group as P.Item["group"]).length}
        <section>
          <h2>{title}</h2>
          <div class="list general">
            {#each grouped(group as P.Item["group"]) as item (item.name)}
              {@render setting(item)}
            {/each}
          </div>
        </section>
      {/if}
    {/each}
    {#if core && !core.running}
      <section>
        <h2>{tr("Details")}</h2>
        <div class="list">
          {#if core.lines.length}
            <pre class="lines">{core.lines.join("\n")}</pre>
          {:else}
            <div class="item quiet">{tr("Not connected")}</div>
          {/if}
        </div>
      </section>
    {/if}
    <section class="list general">
      {#if updating}
        <div class="setting">
          <button class="item" disabled={!updating.event} onclick={() => updating.event && send(updating.event)}>
            <Icon name={updating.event ? "update" : "wait"} size={14}
                  color={updating.event ? (updating.newer ? TONES.tip.color : TONES[""].color) : TONES.wait.color}/>
            <span>{updating.text}</span>
          </button>
        </div>
      {/if}
      <div class="setting">
        <button class="item" onclick={() => send({ kind: "quit" })}>
          <Icon name="quit" size={14}/>
          <span>{tr("Quit Kalino")}</span>
        </button>
      </div>
    </section>
  </div>
  {#if status}
    <section class="main">
      <h2>{tr("Connect a model")}</h2>
      {#each status.groups.filter((g) => g.providers.length) as g, i (i)}
        <div class="shelf">{g.title}</div>
        <div class="list">
          {#each g.providers as p (p.id)}
            <Provider provider={p} inUse={p.id === status.use} open={open === p.id}
                      ontoggle={() => (open = open === p.id ? "" : p.id)}/>
          {/each}
        </div>
      {/each}
    </section>
  {/if}
</div>

<style>
  .settings {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    align-content: start;
    gap: 14px;
    padding: 14px 12px 18px;
  }
  @media (min-width: 720px) {
    :global(.large) .settings {
      grid-template-columns: minmax(240px, 320px) minmax(0, 560px);
      justify-content: center;
      column-gap: 20px;
    }
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  section {
    margin: 0;
  }
  h2 {
    margin: 0 0 7px 4px;
    font-size: 13px;
    font-weight: 600;
    color: var(--ink);
  }
  .card {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 10px 12px;
    border-radius: 10px;
    background: var(--card);
  }
  .said {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    font-size: 11.5px;
    line-height: 1.4;
    color: var(--icon);
  }
  .said.first {
    font-size: 13px;
    font-weight: 600;
    color: var(--ink);
  }
  .list {
    overflow: hidden;
    border-radius: 10px;
    background: var(--card);
  }
  .shelf {
    margin: 12px 0 6px 4px;
    font-size: 12px;
    font-weight: 500;
    color: var(--icon);
  }
  .list .shelf {
    margin: 0;
    padding: 8px 12px 2px;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-height: 38px;
    box-sizing: border-box;
    padding: 7px 12px;
    border: 0;
    background: none;
    text-align: left;
    font-size: 13px;
    cursor: pointer;
  }
  .item:hover:not(:disabled) {
    background: var(--fill);
  }
  .item:disabled {
    cursor: default;
    color: var(--icon);
  }
  .model {
    color: var(--ink);
  }
  .model :global(svg) {
    color: var(--pale);
  }
  .model.on :global(svg) {
    color: var(--teal);
  }
  .grow {
    flex: 1;
  }
  .quiet {
    color: var(--icon);
    cursor: default;
  }
  .tuning {
    margin-top: 8px;
  }
  .general .setting + .setting::before {       /* a line between rows, from where the words start */
    content: "";
    display: block;
    height: 1px;
    margin-left: 12px;
    background: var(--rule);
  }
  .general div.item {
    cursor: default;
  }
  .general div.item:hover {
    background: none;
  }
  .value {
    min-width: 0;
    max-width: 60%;
    display: flex;
    align-items: center;
    gap: 5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13px;
    color: var(--ink);
  }
  .note {
    padding: 0 12px 9px;
    font-size: 12px;
    line-height: 1.4;
    color: var(--red);
  }
  .push {                                /* a push button as the Mac draws one: white, a hairline and a soft shadow */
    flex: none;
    padding: 3px 10px;
    border: 0;
    border-radius: 6px;
    background: var(--white);
    box-shadow: 0 0 0 0.5px rgb(0 0 0 / 0.18), 0 1px 1.5px rgb(0 0 0 / 0.08);
    font-size: 12.5px;
    color: var(--ink);
    cursor: pointer;
  }
  .push:active {
    background: var(--fill);
  }
  .switch {                               /* the Mac's switch: a well, and a knob that casts a shadow */
    flex: none;
    position: relative;
    width: 32px;
    height: 19px;
    border-radius: 10px;
    background: #e2e2e4;
    box-shadow: inset 0 0 0 0.5px rgb(0 0 0 / 0.08);
    transition: background 0.18s;
  }
  .switch::after {
    content: "";
    position: absolute;
    top: 1.5px;
    left: 1.5px;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: var(--white);
    box-shadow: 0 1px 2px rgb(0 0 0 / 0.22), 0 0 0 0.5px rgb(0 0 0 / 0.06);
    transition: transform 0.18s;
  }
  .switch.on {
    background: var(--teal);
    box-shadow: none;
  }
  .switch.on::after {
    transform: translateX(13px);
  }
  .lines {
    margin: 0;
    padding: 9px 10px;
    font-family: var(--mono);
    font-size: 11px;
    line-height: 1.5;
    color: var(--icon);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
    cursor: text;
  }
  .empty {
    padding: 11px 12px;
    font-size: 13px;
    color: var(--faint);
  }
</style>
