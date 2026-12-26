<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Highlight } from '../lib/types';
  import { relativeDate } from '../lib/util';

  let all = $state<Highlight[]>([]);
  let q = $state('');
  let loaded = $state(false);

  const shown = $derived(
    all.filter((h) => !q.trim() || `${h.text} ${h.note ?? ''} ${h.doc_title ?? ''}`.toLowerCase().includes(q.trim().toLowerCase())),
  );

  onMount(async () => {
    try {
      all = await api.allHighlights();
    } catch (e) {
      app.error(e);
    }
    loaded = true;
  });
</script>

<div class="view card">
  <header>
    <div class="screen-title">
      <div class="eyebrow">Library</div>
      <h1>Highlights</h1>
    </div>
    <input class="input" bind:value={q} placeholder="Filter highlights…" />
    <span class="n">{shown.length}</span>
  </header>
  <div class="rows">
    {#each shown as h (h.id)}
      <button class="h hl-{h.color}" onclick={() => (app.openDocId = h.doc_id)}>
        <span class="text">{h.text}</span>
        {#if h.note}<span class="note">{h.note}</span>{/if}
        <span class="meta">{h.doc_title} · {relativeDate(h.created_at)}</span>
      </button>
    {:else}
      {#if loaded}
        <div class="empty"><strong>No highlights</strong><span>Select text in a document to highlight it.</span></div>
      {/if}
    {/each}
  </div>
</div>

<style>
  .view {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  header {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 14px 18px 12px;
    border-bottom: 1px solid var(--border);
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  .input {
    max-width: 320px;
  }
  .n {
    margin-left: auto;
    color: var(--faint);
    font-weight: 650;
  }
  .rows {
    flex: 1;
    overflow-y: auto;
    padding: 16px 18px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
    gap: 12px;
    align-content: start;
  }
  .h {
    display: grid;
    gap: 8px;
    align-content: start;
    text-align: left;
    padding: 14px 16px;
    border-radius: 10px;
    border: 1px solid var(--border);
    border-left: 3px solid rgb(var(--hl));
    background: rgba(4, 9, 16, 0.35);
  }
  .h:hover {
    border-color: var(--border-strong);
    border-left-color: rgb(var(--hl));
  }
  .text {
    font-family: var(--serif);
    font-size: 15.5px;
    line-height: 1.5;
    display: -webkit-box;
    -webkit-line-clamp: 7;
    line-clamp: 7;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .note {
    color: var(--muted);
  }
  .meta {
    font-size: 11.5px;
    color: var(--faint);
  }
  .empty {
    grid-column: 1 / -1;
  }
  @media (max-width: 760px) {
    header {
      padding: 8px 12px;
    }
    .input {
      max-width: none;
    }
    .rows {
      padding: 12px;
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
