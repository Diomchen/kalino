<!-- A pop-up button as the Mac draws one in its settings: the value chosen, by its name, and ⌃⌄ after it; a click opens
     the choices. A placeholder shows while nothing is chosen yet, and a value not among the choices as it is. The name
     is drawn as plain text, so the button is as wide as its words (and a long one ends in an ellipsis where the row
     is narrower): WebKit sizes a select a few pixels short of its widest choice and clips the end of a short value
     ("30" showed as "3"). The select lies over it unseen and opens the system's menu of choices. -->
<script lang="ts">
  import Icon from "./Icon.svelte";

  let { label, value, choices, names, placeholder = "", onchange }: {
    label: string;
    value: string;
    choices: string[];
    names?: string[];
    placeholder?: string;
    onchange: (value: string) => void;
  } = $props();

  const at = $derived(choices.indexOf(value));
  const name = $derived(at < 0 ? value : (names?.[at] ?? value));     // one not among the choices (a model kept before), as it is
</script>

<span class="popup">
  <span class={["name", { unset: !name }]}>{name || placeholder}</span>
  <Icon name="updown" size={12}/>
  <select aria-label={label} {value} onchange={(e) => onchange(e.currentTarget.value)}>
    {#if placeholder}
      <option value="" disabled>{placeholder}</option>
    {/if}
    {#each choices as c, i (c)}
      <option value={c}>{names?.[i] ?? c}</option>
    {/each}
  </select>
</span>

<style>
  .popup {
    position: relative;
    display: flex;
    align-items: center;
    gap: 4px;
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
    margin: -4px -6px -4px 0;
    padding: 4px 6px 4px 8px;
    border-radius: 6px;
    color: var(--faint);
  }
  .popup:hover {
    background: var(--fill);
  }
  .popup:has(select:focus-visible) {
    outline: 2px solid var(--teal);
    outline-offset: -1px;
  }
  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13px;
    color: var(--ink);
  }
  .name.unset {
    color: var(--faint);
  }
  .popup :global(svg) {
    flex: none;
  }
  select {
    appearance: none;
    -webkit-appearance: none;
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    margin: 0;
    border: 0;
    opacity: 0;
    font: inherit;
    font-size: 13px;
    cursor: pointer;
  }
</style>
