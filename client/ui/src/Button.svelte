<!-- A button with words: a pale grey fill and dark words, or Kalino's teal with white ones for the one to press first. -->
<script lang="ts">
  import type { Snippet } from "svelte";

  let { primary = false, type = "button", disabled = false, onclick, children }: {
    primary?: boolean;
    type?: "button" | "submit";
    disabled?: boolean;
    onclick?: () => void;
    children: Snippet;
  } = $props();
</script>

<button class={{ primary }} {type} {disabled} {onclick}>{@render children()}</button>

<style>
  button {
    padding: 5px 13px;
    border: 0;
    border-radius: 6px;
    background: var(--fill);
    color: var(--ink);
    font-size: 12.5px;
    cursor: pointer;
  }
  .primary {
    background: var(--teal);
    color: var(--white);
  }
  button:disabled {
    opacity: 0.45;
    cursor: default;
  }
</style>
