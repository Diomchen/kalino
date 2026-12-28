<!-- A small control drawn as its icon, its words for the pointer and for a screen reader: dark grey, on a pale square
     under the pointer; lit, a filled teal circle with the icon in white (the microphone while the user is heard). -->
<script lang="ts">
  import type { IconName } from "./look";
  import Icon from "./Icon.svelte";

  let { label, icon, lit = false, onclick }: { label: string; icon: IconName; lit?: boolean; onclick: () => void } =
    $props();
</script>

<button class={{ lit }} title={label} aria-label={label} {onclick}>
  <Icon name={icon}/>
</button>

<style>
  button {
    flex: none;
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--icon);
    cursor: pointer;
  }
  button:hover {
    background: var(--fill);
    color: var(--ink);
  }
  .lit, .lit:hover {
    border-radius: 50%;
    background: var(--teal);
    color: var(--white);
  }
</style>
