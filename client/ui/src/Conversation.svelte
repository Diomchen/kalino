<!-- The conversation, scrolled. It follows a new or rewritten line only while the user is at its end (or near it);
     scrolled up to read, it stays where it is. -->
<script lang="ts">
  import { tick } from "svelte";
  import type { Row } from "./conversation";
  import Line from "./Line.svelte";

  let { rows }: { rows: Row[] } = $props();
  let scroller: HTMLElement | undefined = $state();

  /** Before each change is drawn: at the end then, the end is where it is after. */
  $effect.pre(() => {
    void rows;
    const el = scroller;
    if (el && el.scrollTop + el.clientHeight >= el.scrollHeight - 40) {
      tick().then(() => el.scrollTo(0, el.scrollHeight));
    }
  });
</script>

<div class="scroll" bind:this={scroller}>
  <div class="lines">
    {#each rows as row (row.id)}
      <Line {row}/>
    {/each}
  </div>
</div>

<style>
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }
  .lines {
    display: flex;
    flex-direction: column;
    gap: 18px;
    box-sizing: border-box;
    max-width: var(--column);
    margin: 0 auto;
    padding: 16px 14px;
  }
</style>
