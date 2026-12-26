<script lang="ts">
  import { EyeOff } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Highlight } from '../lib/types';
  import { relativeDate } from '../lib/util';
  import HighlightImage from './HighlightImage.svelte';

  let all = $state<Highlight[]>([]);
  let q = $state('');
  let loaded = $state(false);

  const shown = $derived(
    all.filter((h) => !q.trim() || `${h.text} ${h.note ?? ''} ${h.doc_title ?? ''}`.toLowerCase().includes(q.trim().toLowerCase())),
  );

  /** The filter is in the view, so that it is still there after a look at a document. */
  const tag = $derived(app.view.kind === 'highlights' ? app.view.tag : undefined);
  /** The most used tags first. The chosen one stays when its last highlight lost it, so that the user sees what is chosen. */
  const tags = $derived.by(() => {
    const used = [...app.highlightTags].sort((a, b) => b.count - a.count);
    return tag === undefined || used.some((t) => t.name === tag) ? used : [{ name: tag, count: 0 }, ...used];
  });

  /** Only those that the daily review never shows. */
  const never = $derived(app.view.kind === 'highlights' && app.view.review === 'never' && app.settings.dailyReview);

  let asked = 0;
  $effect(() => {
    const [wanted, review] = [tag, never];
    // Another device can have changed them.
    app.revision;
    untrack(() => load(wanted, review));
  });

  async function load(wanted: string | undefined, review: boolean) {
    const id = ++asked;
    app.loadHighlightTags();
    try {
      const answer = await api.allHighlights(wanted, review ? 'never' : undefined);
      if (id !== asked) return;
      all = answer;
    } catch (e) {
      if (id !== asked) return;
      // Not the highlights of the tag from before.
      all = [];
      app.error(e);
    }
    loaded = true;
  }

  /** It stays in the list until the next load, so that the user sees what happened. */
  async function bringBack(h: Highlight) {
    const show = (review: Highlight['review']) => (all = all.map((x) => (x.id === h.id ? { ...x, review } : x)));
    show(null);
    if (!(await app.setFrequency(h, 'normal'))) show('never');
  }

  const choose = (name?: string) => (app.view = { kind: 'highlights', ...(name !== undefined && { tag: name }) });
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
  {#if tags.length || app.settings.dailyReview}
    <div class="tags scroll-x" role="group" aria-label="Filter the highlights">
      <button class={[tag === undefined && !never && 'on']} aria-pressed={tag === undefined && !never} onclick={() => choose()}>All</button>
      {#each tags as t (t.name)}
        <button class={[t.name === tag && 'on']} aria-pressed={t.name === tag} onclick={() => choose(t.name === tag ? undefined : t.name)}><span>{t.name}</span> <b>{t.count}</b></button>
      {/each}
      {#if app.settings.dailyReview}
        <button class={[never && 'on']} aria-pressed={never} onclick={() => (never ? choose() : (app.view = { kind: 'highlights', review: 'never' }))}><EyeOff size={13} /> <span>Not in the review</span></button>
      {/if}
    </div>
  {/if}
  <div class="rows">
    {#each shown as h (h.id)}
      <div class="cell">
        <button class="h hl-{h.color}" onclick={() => (app.openDocId = h.doc_id)}>
          {#if h.image}<HighlightImage {h} />{/if}
          <span class="text">{h.text}</span>
          {#if h.note}<span class="note">{h.note}</span>{/if}
          {#if h.tags.length}
            <span class="chips">{#each h.tags as name (name)}<span class="chip"><span>{name}</span></span>{/each}</span>
          {/if}
          <span class="meta">{h.doc_title} · {relativeDate(h.created_at)}</span>
        </button>
        {#if never || (h.review === 'never' && app.settings.dailyReview)}
          <div class="out">
            {#if h.review === 'never'}
              <span>Not in the daily review</span><button class="btn" onclick={() => bringBack(h)}>Bring back</button>
            {:else}
              <span>Back in the daily review</span>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      {#if loaded}
        <div class="empty">
          {#if never && !all.length}
            <strong>The daily review can show all your highlights</strong><button class="btn" onclick={() => choose()}>Show all highlights</button>
          {:else if tag !== undefined && !all.length}
            <strong>No highlights with this tag</strong><button class="btn" onclick={() => choose()}>Show all highlights</button>
          {:else}
            <strong>No highlights</strong><span>Select text in a document to highlight it.</span>
          {/if}
        </div>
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
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    max-height: 104px;
    overflow-y: auto;
    padding: 10px 18px;
    border-bottom: 1px solid var(--border);
  }
  .tags button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 260px;
    height: 26px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
  }
  .tags button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tags b {
    font-weight: 500;
    font-variant-numeric: tabular-nums;
  }
  .tags button span,
  .chip span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    min-width: 0;
  }
  .chip {
    max-width: 100%;
  }
  .rows {
    flex: 1;
    overflow-y: auto;
    padding: 16px 18px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
    /* On a touch screen a button has a smallest height, and rows of buttons would shrink to it. */
    grid-auto-rows: max-content;
    gap: 12px;
    align-content: start;
  }
  .cell {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    align-content: start;
  }
  .out {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding-left: 4px;
    font-size: 12px;
    color: var(--muted);
  }
  .h {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    align-content: start;
    text-align: left;
    padding: 14px 16px;
    border-radius: 10px;
    border: 1px solid var(--border);
    border-left: 3px solid var(--bar);
    background: var(--well);
  }
  .h:hover {
    border-color: var(--border-strong);
    border-left-color: var(--bar);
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
    .tags {
      flex-wrap: nowrap;
      padding: 8px 12px;
    }
    .tags button {
      height: 40px;
    }
    .rows {
      padding: 12px;
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
