<!-- Under the conversation, a card: a box to type to Kalino in (Enter sends what is in it, Shift-Enter starts a new line,
     and Enter that ends a word being put together in an input method only ends it), and under it, as a toolbar, stopping
     what is under way and a new conversation. The box grows with its words, up to six lines; the card's edge turns teal
     while it has the keyboard. -->
<script lang="ts">
  import { tr } from "./host";
  import Knob from "./Knob.svelte";

  let { onsay, onstop, onnew }: { onsay: (text: string) => void; onstop: () => void; onnew: () => void } = $props();
  let text = $state("");
  let box: HTMLTextAreaElement | undefined = $state();

  function keydown(e: KeyboardEvent) {
    // 229: Safari's key code for the Enter an input method takes (its isComposing already false then)
    if (e.key !== "Enter" || e.shiftKey || e.isComposing || e.keyCode === 229) {
      return;
    }
    e.preventDefault();
    const said = text.trim();
    if (said) {
      onsay(said);
      text = "";
    }
  }

  $effect(() => {
    void text;
    if (box) {
      box.style.height = "auto";
      box.style.height = `${Math.min(box.scrollHeight, 6 * 20 + 13)}px`;
    }
  });
</script>

<footer>
  <textarea bind:this={box} bind:value={text} rows="1" placeholder={tr("Message")}
            aria-label={tr("Message")} onkeydown={keydown}></textarea>
  <div class="tools">
    <Knob label={tr("Stop")} icon="stop" onclick={onstop}/>
    <Knob label={tr("New conversation")} icon="new" onclick={onnew}/>
  </div>
</footer>

<style>
  footer {
    flex: none;
    box-sizing: border-box;
    width: min(calc(100% - 24px), calc(var(--column) - 24px));
    margin: 0 auto 12px;
    padding: 2px 6px 6px;
    border: 1px solid var(--edge);
    border-radius: 12px;
    background: var(--white);
  }
  footer:focus-within {
    border-color: var(--teal);
  }
  textarea {
    display: block;
    width: 100%;
    min-height: 46px;
    box-sizing: border-box;
    resize: none;
    padding: 9px 6px 4px;
    border: 0;
    background: transparent;
    font-size: 14px;
    line-height: 20px;
  }
  textarea:focus-visible {
    outline: none;
  }
  .tools {
    display: flex;
    gap: 2px;
  }
</style>
