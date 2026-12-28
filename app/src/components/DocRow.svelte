<script lang="ts">
  import { kindName, problemName, problemSentence } from '../lib/organize';
  import type { Doc } from '../lib/types';
  import { readingTime, relativeDate } from '../lib/util';
  import { Globe, Highlighter, LoaderCircle, TriangleAlert } from '@lucide/svelte';
  import Cover from './Cover.svelte';
  import TopicChips from './TopicChips.svelte';

  let { doc, focused = false, onopen, onfocus }: { doc: Doc; focused?: boolean; onopen: () => void; onfocus?: () => void } = $props();
  let el: HTMLElement;

  $effect(() => {
    if (focused) el?.scrollIntoView({ block: 'nearest' });
  });
</script>

<div bind:this={el} class={['row', focused && 'focused']} role="button" tabindex="-1" onclick={(e) => (e.target as Element).closest('.topic') || onopen()} onkeydown={() => {}} onmousemove={onfocus}>
  <span class={['unseen', !doc.seen && 'on']}></span>
  <Cover {doc} />
  <div class="body">
    <div class="title">{doc.title}</div>
    {#if doc.status === 'processing'}
      <div class="excerpt state"><LoaderCircle size={12} class="spin" /><span>{doc.category === 'pdf' ? 'Reading the text…' : 'Reading the page…'}</span></div>
    {:else if doc.status === 'failed'}
      <div class="excerpt state failed"><TriangleAlert size={12} /><span>{doc.error ?? 'Margin could not read this page.'}</span></div>
    {:else if doc.summary || doc.excerpt}<div class="excerpt">{doc.summary || doc.excerpt}</div>{/if}
    <div class="meta">
      {#if doc.site_name}<span class="site">{doc.site_name}</span>{/if}
      {#if doc.author}<span>{doc.author}</span>{/if}
      {#if doc.word_count}<span>{readingTime(doc.word_count)}</span>{/if}
      {#if doc.kind}<span>{kindName(doc.kind)}</span>{/if}
      {#if doc.highlight_count}<span class="hl"><Highlighter size={11} /> {doc.highlight_count}</span>{/if}
      {#if doc.shared_at}<span class="shared" role="img" title="Shared" aria-label="Shared"><Globe size={11} /></span>{/if}
      {#if doc.problem}<span class="problem" title={problemSentence(doc.problem)}><TriangleAlert size={11} /> {problemName(doc.problem)}</span>{/if}
      {#each doc.tags as tag}<span class="chip">{tag}</span>{/each}
      <TopicChips topics={doc.topics ?? []} inRow />
    </div>
  </div>
  <div class="side">
    <span>{relativeDate(doc.saved_at)}</span>
    {#if doc.reading_progress > 0.01}
      <span class="progress" title="{Math.round(doc.reading_progress * 100)}% read"><i style="width:{doc.reading_progress * 100}%"></i></span>
    {/if}
  </div>
</div>

<style>
  .row {
    position: relative;
    display: flex;
    align-items: center;
    gap: 13px;
    padding: 11px 14px 11px 18px;
    border-radius: 10px;
    border: 1px solid transparent;
    outline: none;
  }
  .row.focused {
    background: var(--panel-hover);
    border-color: var(--border-strong);
  }
  .row.focused::before {
    content: '';
    position: absolute;
    left: -1px;
    top: 12px;
    bottom: 12px;
    width: 3px;
    border-radius: 3px;
    background: var(--accent);
  }
  .unseen {
    position: absolute;
    left: 7px;
    width: 6px;
    height: 6px;
    border-radius: 50%;
  }
  .unseen.on {
    background: var(--accent);
    box-shadow: var(--glow);
  }
  .body {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 3px;
  }
  .title {
    font-size: 14.5px;
    font-weight: 620;
    letter-spacing: -0.005em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .excerpt {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--faint);
  }
  .state :global(svg) {
    flex: none;
  }
  .state span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .state :global(.spin) {
    color: var(--accent);
    animation: spin 1.1s linear infinite;
  }
  .state.failed {
    color: var(--muted);
  }
  .state.failed :global(svg) {
    color: var(--danger);
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: var(--faint);
    overflow: hidden;
    white-space: nowrap;
  }
  .meta > span:not(.chip):not(:first-child)::before {
    content: '·';
    margin-right: 6px;
  }
  .site {
    color: var(--accent);
    font-weight: 600;
  }
  .hl {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--gold);
  }
  .problem {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--warn);
    font-weight: 600;
  }
  .shared {
    display: inline-flex;
    align-items: center;
    color: var(--muted);
  }
  .side {
    flex: none;
    display: grid;
    justify-items: end;
    gap: 7px;
    font-size: 11.5px;
    color: var(--faint);
    font-variant-numeric: tabular-nums;
  }
  .progress {
    width: 54px;
    height: 3px;
    border-radius: 3px;
    background: var(--track);
    overflow: hidden;
  }
  .progress i {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: 3px;
  }
  /* Room for the button with the actions of the row (`DocList.svelte`). */
  @media (max-width: 760px), (hover: none) {
    .row {
      padding-right: 48px;
    }
  }
  @media (max-width: 760px) {
    .row {
      display: grid;
      grid-template-columns: auto minmax(0, 1fr);
      gap: 4px 12px;
    }
    .row > :global(.cover) {
      grid-row: span 2;
      align-self: start;
      width: 60px;
      height: 46px;
    }
    .title {
      display: -webkit-box;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      -webkit-box-orient: vertical;
      white-space: normal;
      overflow-wrap: anywhere;
    }
    /* The place around a topic where a finger works reaches out of the line. */
    .meta {
      flex-wrap: wrap;
      gap: 3px 8px;
      overflow: visible;
    }
    .meta > span {
      max-width: 100%;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    /* A dot would be the first thing on the next line. */
    .meta > span:not(.chip):not(:first-child)::before {
      content: none;
    }
    .side {
      display: flex;
      align-items: center;
      gap: 10px;
    }
  }
</style>
