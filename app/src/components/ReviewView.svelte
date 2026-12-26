<script lang="ts">
  import { tick } from 'svelte';
  import { api } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { saveNote } from '../lib/notes';
  import { frequencyOf } from '../lib/queue';
  import type { ActionId } from '../lib/shortcuts';
  import { app } from '../lib/state.svelte';
  import type { Frequency, ReviewItem } from '../lib/types';
  import { copyText, isTyping } from '../lib/util';
  import { ArrowRight, Copy, EyeOff, Minus, Plus } from '@lucide/svelte';
  import HighlightImage from './HighlightImage.svelte';
  import HighlightTags from './HighlightTags.svelte';
  import NoteField from './NoteField.svelte';

  const review = $derived(app.review);
  const items = $derived(review && 'items' in review ? review.items : []);
  /** The one that the user came back to, or else the first that is not done. */
  const h = $derived(items.find((x) => x.id === app.reviewAt && !x.done) ?? items.find((x) => !x.done));
  const id = $derived(h?.id);
  const place = $derived(h ? items.indexOf(h) + 1 : 0);
  const frequency = $derived(h ? frequencyOf(h) : 'normal');

  const FREQUENCIES: Record<Frequency, string> = { often: 'Comes back more often', normal: '', rarely: 'Comes back less often', never: '' };
  /** From the least to the most. "Never" has a button of its own. */
  const STEPS: Frequency[] = ['rarely', 'normal', 'often'];

  let tagging = $state(false);
  let noteEl = $state<HTMLTextAreaElement>();
  let tagInput = $state<HTMLInputElement>();
  let body = $state<HTMLElement>();

  $effect(() => {
    // Another device can have changed something, or the day is another one.
    app.revision;
    app.loadReview();
  });

  // The next highlight starts at its beginning.
  $effect(() => {
    id;
    tagging = false;
    if (body) body.scrollTop = 0;
  });

  const next = () => h && app.reviewDone(h);
  const never = () => h && app.setFrequency(h, 'never');
  const step = (by: 1 | -1) => {
    const to = STEPS[STEPS.indexOf(frequency) + by];
    if (h && to) app.setFrequency(h, to);
  };

  function open() {
    if (!h) return;
    app.reviewAt = h.id;
    app.openAt(h);
  }

  async function copy() {
    if (!h) return;
    if (await copyText(h.image ?? h.text)) app.toast(h.image ? 'Address copied' : 'Copied');
    else app.toast('Margin could not copy the text.', 'error');
  }

  async function editTags() {
    app.loadHighlightTags();
    tagging = true;
    await tick();
    tagInput?.focus();
  }

  async function setTags(of: ReviewItem, tags: string[]) {
    try {
      const { tags: now, updated_at } = await api.updateHighlight(of, { tags });
      app.patchReview(of.id, { tags: now, updated_at });
    } catch (e) {
      app.error(e);
    }
  }

  const sendNote = (of: string, note: string, base: string) => saveNote('highlight', of, note, base, ({ note, updated_at }) => app.patchReview(of, { note, updated_at }));

  function onKey(e: KeyboardEvent) {
    // The other keys work again, and the note is sent. In the tags, Escape ends the edit by itself.
    if (e.key === 'Escape' && !e.isComposing && noteEl && e.target === noteEl) return noteEl.blur();
    if (!h || isTyping(e) || app.dialogOpen || document.querySelector('.overlay')) return;
    const action = app.actionFor(e, 'review');
    if (!action) return;
    e.preventDefault();
    // A key that is held must not go through all of them.
    if (e.repeat) return;
    const run: Record<Extract<ActionId, `review.${string}`>, () => void> = {
      'review.next': next,
      'review.often': () => step(1),
      'review.rarely': () => step(-1),
      'review.never': never,
      'review.copy': copy,
      'review.open': open,
      'review.note': () => noteEl?.focus(),
      'review.tags': editTags,
    };
    run[action]();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="view card">
  <header>
    <h1 class="screen-title">Daily review</h1>
    {#if h}<span class="n">{place} of {items.length}</span>{/if}
  </header>
  <div class="body" bind:this={body}>
    {#if h}
      <article>
        <button class="source" title={app.withKey('Open the document', 'review.open')} onclick={open}>
          <b>{h.doc_title}</b>{#if h.doc_author}<span>{h.doc_author}</span>{/if}
        </button>
        <div class="mark hl-{h.color}">
          {#if h.image}<HighlightImage {h} />{/if}
          <blockquote>{h.text}</blockquote>
        </div>
        {#key h.id}
          <NoteField kind="highlight" of={h.id} stored={h.note} send={sendNote} rows={2} placeholder={app.withKey('Add a note…', 'review.note')} bind:element={noteEl} ondone={() => noteEl?.blur()} />
          <HighlightTags tags={h.tags} editing={tagging} onedit={editTags} onchange={(tags) => setTags(h, tags)} ondone={() => (tagging = false)} bind:input={tagInput} />
        {/key}
      </article>
    {:else if !review}
      <div class="empty">Loading…</div>
    {:else if 'error' in review}
      <div class="empty">
        <strong>{review.offline ? 'The review needs a connection.' : 'Could not load the review.'}</strong>
        {#if !review.offline}<span>{review.error}</span>{/if}
        <button class="btn" onclick={() => (connection.away && connection.check(), app.loadReview())}>Try again</button>
      </div>
    {:else if items.length}
      <div class="empty"><strong>Done for today.</strong></div>
    {:else}
      <div class="empty"><strong>Nothing to review today.</strong><span>Your highlights come back here, a few each day: first two days after you make them, and then at longer intervals.</span></div>
    {/if}
  </div>
  {#if h}
    {#snippet key(action: ActionId)}{#if app.keyOf(action)}<kbd>{app.keyOf(action)}</kbd>{/if}{/snippet}
    <footer>
      {#if FREQUENCIES[frequency]}<span class="often">{FREQUENCIES[frequency]}</span>{/if}
      <div class="buttons review-buttons">
        <button class="btn" disabled={frequency === 'often'} onclick={() => step(1)}><Plus size={14} /> More often {@render key('review.often')}</button>
        <button class="btn" disabled={frequency === 'rarely'} onclick={() => step(-1)}><Minus size={14} /> Less often {@render key('review.rarely')}</button>
        <button class="btn" onclick={never}><EyeOff size={14} /> Never again {@render key('review.never')}</button>
        <button class="btn" onclick={copy}><Copy size={14} /> Copy {@render key('review.copy')}</button>
        <button class="btn primary next" onclick={next}>Next <ArrowRight size={14} /> {@render key('review.next')}</button>
      </div>
    </footer>
  {/if}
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
  .n {
    margin-left: auto;
    color: var(--muted);
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 28px 22px;
    display: grid;
    grid-template-columns: minmax(0, 720px);
    justify-content: center;
    /* In the middle, but the beginning of a long one can still be reached. */
    align-content: safe center;
  }
  article {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 18px;
  }
  .source {
    display: grid;
    gap: 2px;
    justify-self: start;
    max-width: 100%;
    text-align: left;
    overflow-wrap: anywhere;
    color: var(--muted);
  }
  .source b {
    color: var(--text);
    font-weight: 650;
  }
  .source:hover b {
    color: var(--accent);
  }
  .mark {
    display: grid;
    gap: 12px;
    padding-left: 18px;
    border-left: 3px solid var(--bar);
  }
  blockquote {
    margin: 0;
    font-family: var(--serif);
    font-size: 24px;
    line-height: 1.5;
    color: var(--quote);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  footer {
    display: grid;
    gap: 8px;
    padding: 12px 18px;
    border-top: 1px solid var(--border);
  }
  .often {
    font-size: 12px;
    color: var(--muted);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .next {
    margin-left: auto;
  }
  .next kbd {
    border-color: currentColor;
    background: none;
    color: inherit;
  }
  .empty {
    line-height: 1.5;
  }
  @media (max-width: 760px) {
    header {
      padding: 8px 12px;
    }
    .body {
      padding: 18px 14px;
    }
    blockquote {
      font-size: 20px;
    }
    footer {
      padding: 10px 12px;
    }
    .buttons {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .buttons .btn {
      justify-content: center;
    }
    .next {
      grid-column: 1 / -1;
      margin: 0;
    }
  }
  @media (max-width: 760px), (hover: none) {
    kbd {
      display: none;
    }
  }
</style>
