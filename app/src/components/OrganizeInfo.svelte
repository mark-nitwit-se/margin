<script lang="ts">
  import { TriangleAlert } from '@lucide/svelte';
  import { connection } from '../lib/connection.svelte';
  import { isOrganized, kindName, languageName, problemSentence } from '../lib/organize';
  import { app } from '../lib/state.svelte';
  import type { Doc } from '../lib/types';
  import TopicChips from './TopicChips.svelte';

  /** What a job or the user said about the document, at the top of the panel of the reader. One button if nobody did. */
  let { doc }: { doc: Doc } = $props();

  let all = $state(false);
  let busy = $state(false);

  const facts = $derived([doc.kind && kindName(doc.kind), doc.language && languageName(doc.language)].filter(Boolean).join(' · '));
  const was = $derived(doc.found_title ?? null);
  const long = $derived((doc.summary?.length ?? 0) > 500);
  const byUser = $derived(doc.edited_fields?.includes('summary'));

  async function putBack() {
    if (busy || was === null || !connection.mayChange(true)) return;
    busy = true;
    try {
      await app.putTitleBack(doc, was);
    } catch (e) {
      app.error(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if isOrganized(doc) || was !== null}
  <section aria-label="Summary">
    <div class="head">
      <span class="eyebrow">Summary</span>
      {#if doc.summary && !byUser}<span class="from">Written by a job</span>{/if}
    </div>
    {#if doc.summary}
      <p class={['summary', long && !all && 'short']} dir="auto">{doc.summary}</p>
      {#if long}<button class="link" aria-expanded={all} onclick={() => (all = !all)}>{all ? 'Show less' : 'Show all'}</button>{/if}
    {/if}
    {#if facts}<p class="facts">{facts}</p>{/if}
    {#if doc.topics?.length}<div class="topics"><TopicChips topics={doc.topics} /></div>{/if}
    {#if doc.problem}<p class="problem"><TriangleAlert size={13} /><span>{problemSentence(doc.problem)}</span></p>{/if}
    {#if was !== null}
      <p class="was">Title corrected. Was: <span class="old" dir="auto">{was}</span></p>
      <button class="link" disabled={busy} onclick={putBack}>Put back</button>
    {/if}
    <div class="row">
      <button class="btn" title={app.withKey('Edit summary and topics', 'reading.describe')} onclick={() => app.describe(doc)}>Edit</button>
      <button class="link" onclick={() => app.openLog(doc)}>What the job changed</button>
    </div>
  </section>
{:else}
  <button class="link none" title={app.withKey('Edit summary and topics', 'reading.describe')} onclick={() => app.describe(doc)}>Add a summary or topics</button>
{/if}

<style>
  section {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
    justify-items: start;
    padding-bottom: 14px;
    border-bottom: 1px solid var(--border);
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    width: 100%;
  }
  .from {
    font-size: 11.5px;
    color: var(--faint);
  }
  p {
    margin: 0;
    max-width: 100%;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .summary {
    color: var(--detail);
    white-space: pre-line;
    user-select: text;
    -webkit-user-select: text;
  }
  .short {
    display: -webkit-box;
    -webkit-line-clamp: 10;
    line-clamp: 10;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .facts,
  .was {
    font-size: 12.5px;
    color: var(--muted);
  }
  .old {
    display: -webkit-box;
    -webkit-line-clamp: 4;
    line-clamp: 4;
    -webkit-box-orient: vertical;
    overflow: hidden;
    padding-left: 8px;
    border-left: 2px solid var(--border-strong);
  }
  .topics {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    max-width: 100%;
  }
  .problem {
    display: flex;
    gap: 7px;
    color: var(--warn);
  }
  .problem :global(svg) {
    flex: none;
    margin-top: 3px;
  }
  .link {
    color: var(--accent);
    font-size: 12.5px;
    font-weight: 600;
    text-align: left;
  }
  .none {
    justify-self: start;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 14px;
  }
  @media (max-width: 760px), (pointer: coarse) {
    .topics {
      gap: 14px 8px;
      padding: 4px 0;
    }
  }
</style>
