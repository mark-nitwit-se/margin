<script lang="ts">
  import { COLORS } from '../lib/highlight';
  import type { Marks } from '../lib/marks';
  import { saveMarkNote } from '../lib/notes';
  import { FREQUENCIES } from '../lib/queue';
  import { app } from '../lib/state.svelte';
  import type { Frequency, Highlight } from '../lib/types';
  import { openExternal } from '../lib/util';
  import NoteField from './NoteField.svelte';
  import { Copy, ExternalLink, Tag, Trash2 } from '@lucide/svelte';

  /** What the user can do with a highlight, beside it in the text. The reader says where, and closes it. */
  let {
    h,
    at,
    away,
    marks,
    link,
    element = $bindable(),
    noteEl = $bindable(),
    onclose,
    ontag,
    onremove,
  }: {
    h: Highlight;
    /** In pixels of the text that scrolls. */
    at: { x: number; y: number };
    /** Hidden while a handle moves, but still there for its size. */
    away: boolean;
    marks: Marks;
    /** Where the highlighted image leads. */
    link: string | null;
    element?: HTMLElement;
    noteEl?: HTMLTextAreaElement;
    onclose: () => void;
    ontag: (id: string) => void;
    onremove: (h: Highlight) => void;
  } = $props();
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class={['pop card', away && 'away']} bind:this={element} style="left:{at.x}px; top:{at.y}px" onmouseup={(e) => e.stopPropagation()}>
  {#key h.id}
    <NoteField kind="highlight" of={h.id} stored={h.note} send={(of, note, base) => saveMarkNote(marks, of, note, base)} rows={3} placeholder="Add a note…" bind:element={noteEl} ondone={onclose} />
  {/key}
  <div class="pop-row">
    {#each COLORS as c (c)}
      <button class={[`dot hl-${c}`, h.color === c && 'on']} aria-label={c} onclick={() => marks.setColor(h, c)}></button>
    {/each}
    <span class="pop-tools">
      <button class="icon-btn" title={app.withKey('Tags', 'reading.highlightTags')} onclick={() => ontag(h.id)}><Tag size={14} /></button>
      {#if link}<button class="icon-btn" title="Open the link" onclick={() => openExternal(link)}><ExternalLink size={14} /></button>{/if}
      <button class="icon-btn" title={h.image ? 'Copy the address' : 'Copy'} onclick={() => app.copyText(h.image ?? h.text)}><Copy size={14} /></button>
      <button class="icon-btn" title="Delete the highlight" onclick={() => onremove(h)}><Trash2 size={14} /></button>
    </span>
  </div>
  {#if app.settings.dailyReview}
    <label class="pop-review">
      Daily review
      <select
        class="input"
        value={app.frequency(h)}
        onchange={(e) => {
          app.setFrequency(h, e.currentTarget.value as Frequency);
          // Offline without a copy, nothing changed.
          e.currentTarget.value = app.frequency(h);
          // The keys of the reader work again.
          e.currentTarget.blur();
        }}
      >
        {#each Object.entries(FREQUENCIES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
  {/if}
</div>

<style>
  .pop {
    position: absolute;
    z-index: 15;
    width: 300px;
    max-width: calc(100% - 16px);
    padding: 9px;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 7px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-note);
    border-color: var(--border-strong);
  }
  .pop-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .pop-review {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: var(--muted);
  }
  .pop-review .input {
    flex: 1;
    min-width: 0;
    height: 30px;
  }
  /* They go to a line of their own together. */
  .pop-tools {
    display: flex;
    gap: inherit;
    margin-left: auto;
  }
  .dot {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--bar);
    opacity: var(--dot-rest);
    border: 2px solid transparent;
  }
  .dot.on {
    opacity: 1;
    border-color: var(--strong);
  }
  .away {
    visibility: hidden;
    pointer-events: none;
  }
  @media (max-width: 760px), (pointer: coarse) {
    /* The dots keep their size. The area around them is for the finger. */
    .dot {
      position: relative;
      min-width: 0;
      min-height: 0;
      margin: 11px;
    }
    .dot::after {
      content: '';
      position: absolute;
      width: 40px;
      height: 40px;
      inset: -13px;
    }
    .pop-row {
      gap: 0;
    }
  }
</style>
