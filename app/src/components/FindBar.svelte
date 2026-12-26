<script lang="ts">
  import { onMount } from 'svelte';
  import { isFindSelection, type Finder, type FindState } from '../lib/find';
  import { app } from '../lib/state.svelte';
  import { focusAfterKey } from '../lib/util';
  import { ChevronDown, ChevronUp, Search, X } from '@lucide/svelte';

  let { finder, found, onclose }: { finder: Finder; found: FindState; onclose: () => void } = $props();

  /** A search starts this long after the last key, because it can take some time in a long text. */
  const DELAY = 90;

  let text = $state(app.findText);
  let bar: HTMLElement;
  let input: HTMLInputElement;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const words = $derived.by(() => {
    const { index, total, done } = found;
    if (!text.trim()) return '';
    if (!total) return done ? (found.noText ? '' : 'No matches') : 'Searching…';
    const all = `${total.toLocaleString('en')}${done ? '' : '+'}`;
    return index < 0 ? `${all} ${total === 1 ? 'match' : 'matches'}` : `${(index + 1).toLocaleString('en')} of ${all}`;
  });

  // The old text is marked again, but the reader stays where it is until the user asks for a match.
  onMount(() => {
    finder.search(text, false);
    return () => clearTimeout(timer);
  });

  export function focus() {
    input.focus();
    input.select();
  }

  export const hasFocus = () => bar.contains(document.activeElement);

  /** Where the caret was in the field, before the find selected a match in the text. */
  let caret: [number, number] = [0, 0];
  function keepCaret() {
    if (!isFindSelection(getSelection())) caret = [input.selectionStart ?? text.length, input.selectionEnd ?? text.length];
  }

  function search() {
    keepCaret();
    clearTimeout(timer);
    timer = undefined;
    finder.search(text, true);
  }

  function onInput() {
    app.findText = text;
    keepCaret();
    clearTimeout(timer);
    timer = setTimeout(search, DELAY);
  }

  function step(by: 1 | -1) {
    // The search of the last key has not started yet, and it goes to a match itself.
    if (timer) search();
    else {
      keepCaret();
      finder.step(by);
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onclose();
    } else if (e.key === 'Enter' && e.target === input) {
      e.preventDefault();
      step(e.shiftKey ? -1 : 1);
    } else if (e.target === input && isFindSelection(getSelection())) {
      // Without the marks, the match is selected. The field has the focus but no caret then, and what the user types would be lost.
      input.setSelectionRange(...caret);
    }
  }

  /** The field keeps the focus when a button is pressed, and with it the on-screen keyboard. */
  const keepFocus = (e: MouseEvent) => e.preventDefault();

  function press(e: MouseEvent, by: 1 | -1) {
    const button = e.currentTarget as HTMLElement;
    step(by);
    focusAfterKey(e, () => button);
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="find" role="search" bind:this={bar} onkeydown={onKey}>
  <span class="icon"><Search size={14} /></span>
  <input bind:this={input} bind:value={text} oninput={onInput} placeholder="Find in document" aria-label="Find in document" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="search" />
  <span class="count" role="status">{words}</span>
  <button class="icon-btn" title="Previous match (⇧↵)" aria-label="Previous match" disabled={!found.total} onmousedown={keepFocus} onclick={(e) => press(e, -1)}><ChevronUp size={16} /></button>
  <button class="icon-btn" title="Next match (↵)" aria-label="Next match" disabled={!found.total} onmousedown={keepFocus} onclick={(e) => press(e, 1)}><ChevronDown size={16} /></button>
  <button class="icon-btn" title="Close (Esc)" aria-label="Close the find bar" onclick={onclose}><X size={16} /></button>
  {#if found.noText && text.trim()}<p role="status">This PDF has no text to search</p>{/if}
</div>

<style>
  .find {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px;
    padding: 5px 10px;
    border-bottom: 1px solid var(--border);
    background: var(--panel-solid);
  }
  .icon {
    display: grid;
    margin: 0 6px;
    color: var(--faint);
  }
  input {
    flex: 1;
    min-width: 0;
    height: 30px;
    background: none;
    border: none;
    outline: none;
  }
  .count {
    margin: 0 8px;
    color: var(--muted);
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .icon-btn:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .find:focus-within {
    border-color: var(--accent);
  }
  p {
    flex-basis: 100%;
    margin: 0 6px 5px;
    color: var(--muted);
  }
  @media (max-width: 760px), (pointer: coarse) {
    .find {
      padding: 2px 4px;
      gap: 0;
    }
    input {
      height: 40px;
    }
  }
  @media (max-width: 760px) {
    .icon {
      display: none;
    }
    input {
      padding-left: 10px;
    }
  }
</style>
