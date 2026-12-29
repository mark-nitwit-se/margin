<script lang="ts">
  import { untrack } from 'svelte';
  import { LoaderCircle } from '@lucide/svelte';
  import { api, ApiError } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { addressOfImage, flatText } from '../lib/highlight';
  import { prepareArticle } from '../lib/images';
  import { moveMarks, type MarkedText } from '../lib/movemarks';
  import { app } from '../lib/state.svelte';
  import type { Doc, Highlight, NewVersion } from '../lib/types';

  /** The new version of an article that the user asked for with "Fetch again": how far it is, and what to do with it. */
  let {
    doc,
    highlights,
    version = $bindable(),
    showing = $bindable(),
    onanswer,
    onreload,
    onjump,
  }: {
    doc: Doc;
    highlights: Highlight[];
    /** What the server has, or null while nobody knows it here. */
    version: NewVersion | null;
    /** The reader shows the new version. */
    showing: boolean;
    /** The document after a change, without its text. */
    onanswer: (doc: Doc) => void;
    /** The text or the highlights can be other ones now. */
    onreload: () => Promise<void>;
    onjump: (h: Highlight) => void;
  } = $props();

  const LOOK_AGAIN = 2000;
  let busy = $state(false);
  let failed = $state('');

  // By themselves, so that another object with the same document is no reason to ask again.
  const id = $derived(doc.id);
  const refetch = $derived(doc.refetch);
  /** Goes up when the server refused something. Another device can have discarded this version and fetched the next one, and `refetch` says `ready` for both. */
  let refused = $state(0);
  // Not each device has a sync that says when the fetch is done, so this asks too.
  $effect(() => {
    const now = refetch;
    void refused;
    if (connection.away) return;
    let gone = false;
    const look = async () => {
      try {
        const found = await api.newVersion(id);
        if (gone) return;
        failed = '';
        if (found.state !== now) return void onreload();
        if (now !== 'pending' && found.id !== version?.id) version = found;
      } catch (e) {
        if (gone) return;
        // Another device kept or discarded it.
        if (e instanceof ApiError && e.status === 404) return void onreload();
        failed = (e as Error).message;
      }
    };
    untrack(() => {
      // One that shows stays until there is another one.
      if (version?.state !== now) version = null;
      look();
    });
    const timer = now === 'pending' ? setInterval(look, LOOK_AGAIN) : undefined;
    return () => {
      gone = true;
      clearInterval(timer);
    };
  });

  /** A text with its images, in elements that are not in the page. They have the same offsets as those in the reader. */
  function textIn(html: string): MarkedText {
    const { text, breaks, images } = flatText(prepareArticle(html, []));
    return { text, breaks, images: images.map(({ img, at }) => ({ address: addressOfImage(img), at })) };
  }
  const from = $derived(textIn(doc.content_html ?? ''));
  const to = $derived(version?.state === 'ready' ? textIn(version.content_html ?? '') : null);
  const moved = $derived(to && moveMarks(from, to, highlights));
  const same = $derived(!!to && to.text === from.text);
  const words = (n: number) => `${n.toLocaleString('en')} ${n === 1 ? 'word' : 'words'}`;

  async function keep() {
    if (busy || !version || !moved || moved.lost.length) return;
    busy = true;
    try {
      await api.keepVersion(doc.id, version.id, moved.places);
      showing = false;
      app.toast('The article has the new version now');
    } catch (e) {
      app.error(e);
      refused++;
    }
    // After an error too: then the highlights or the new version are not those that this bar knows.
    await onreload();
    busy = false;
  }

  async function drop() {
    if (busy) return;
    busy = true;
    try {
      // Only the one that the user saw.
      onanswer(await api.dropVersion(doc.id, refetch === 'ready' ? version?.id : undefined));
      showing = false;
    } catch (e) {
      app.error(e);
      refused++;
    }
    busy = false;
  }
</script>

<div class="version" role="status">
  {#if doc.refetch === 'pending'}
    <LoaderCircle size={14} class="spin" />
    <span class="what">Fetching the page again…</span>
    <span class="acts"><button disabled={busy} onclick={drop}>Cancel</button></span>
  {:else if doc.refetch === 'failed'}
    <span class="what">Margin could not fetch the page again. {version?.error ?? ''}</span>
    <span class="acts"><button disabled={busy} onclick={drop}>Dismiss</button></span>
  {:else if !version || !moved}
    <span class="what">There is a new version. {connection.away ? 'It needs a connection.' : failed || 'Loading it…'}</span>
  {:else}
    <span class="what">{same ? `New version: the same text, ${words(version.word_count)}` : `New version: ${words(version.word_count)} (was ${doc.word_count.toLocaleString('en')})`}</span>
    <span class="acts">
      <button onclick={() => (showing = !showing)}>{showing ? 'Show old' : 'Show new'}</button>
      {#if !moved.lost.length}<button disabled={busy} onclick={keep}>Keep new</button>{/if}
      <button disabled={busy} onclick={drop}>Keep old</button>
    </span>
    {#if moved.lost.length}
      <div class="lost">
        <span>{moved.lost.length === 1 ? 'One highlight is' : `${moved.lost.length} highlights are`} not in the new version. To keep the new version, delete {moved.lost.length === 1 ? 'it' : 'them'} in the old one first:</span>
        <ul>
          {#each moved.lost as h (h.id)}<li><button title="Show this highlight in the old version" onclick={() => onjump(h)}>{h.image ? `Image: ${h.text}` : h.text}</button></li>{/each}
        </ul>
      </div>
    {/if}
  {/if}
</div>

<style>
  .version {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 8px;
    padding: 2px 8px 2px 14px;
    border-bottom: 1px solid var(--border);
    color: var(--muted);
    font-size: 13px;
  }
  .what {
    flex: 1 1 200px;
    padding: 6px 0;
    overflow-wrap: anywhere;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    margin-left: -8px;
  }
  .acts button {
    min-height: 40px;
    padding: 0 8px;
    color: var(--accent);
    font-weight: 600;
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .lost {
    flex: 1 0 100%;
    min-width: 0;
    padding: 2px 0 8px;
  }
  .lost ul {
    max-height: min(180px, 25vh);
    margin: 4px 0 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }
  .lost li button {
    width: 100%;
    min-height: 32px;
    padding: 4px 10px;
    border-left: 2px solid var(--accent-line);
    color: var(--text);
    font-family: var(--serif);
    text-align: left;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lost li button:hover {
    background: var(--accent-soft);
  }
</style>
