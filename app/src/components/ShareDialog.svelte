<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { api } from '../lib/api';
  import type { SharePreview } from '../lib/shares';
  import type { Doc } from '../lib/types';
  import { longDay } from '../lib/util';
  import ShareLink from './ShareLink.svelte';

  let { doc }: { doc: Doc } = $props();

  let sharedAt = $state(untrack(() => doc.shared_at ?? null));
  /** The link that was made just now. Only here, and only while the dialog is open: the server has no more than its hash. */
  let link = $state('');
  /** What the user must say yes to first. */
  let asking = $state<'new' | 'off' | null>(null);
  let busy = $state(false);
  let error = $state('');
  let pressedBeside = false;
  let dialog: HTMLElement;

  /** What the page shows of the title and the address, from the server. No link is made before the user can see it. */
  let preview = $state<SharePreview | null>(null);

  onMount(() => {
    focus('.main');
    look();
  });

  async function look() {
    error = '';
    try {
      preview = await api.sharePreview(doc.id);
      // Another device can have made a link, or turned it off.
      if (!link) sharedAt = preview.shared_at;
    } catch (e) {
      error = (e as Error).message;
    }
  }

  /** The control that had the focus can be gone. */
  async function focus(what: string) {
    await tick();
    dialog?.querySelector<HTMLElement>(what)?.focus();
  }

  function close() {
    if (!busy && app.sharing === doc) app.sharing = null;
  }

  function ask(what: typeof asking) {
    asking = what;
    error = '';
    focus('.main');
  }

  async function run(what: () => Promise<void>) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await what();
      asking = null;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
    if (!error) focus(link ? '.input' : '.main');
  }

  const make = () =>
    run(async () => {
      const made = await app.share(doc);
      [link, sharedAt] = [made.link, made.shared_at];
    });

  const turnOff = () =>
    run(async () => {
      await app.unshare(doc);
      [link, sharedAt] = ['', null];
    });

  function onKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' || e.isComposing) return;
    if (asking && !busy) ask(null);
    else close();
  }
</script>

<svelte:window onkeydown={onKey} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && close()}
>
  <div class="dialog" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="share-heading">
    <h2 id="share-heading">Share highlights</h2>
    {#if asking}
      <p class="title">{doc.title}</p>
      <p>
        {asking === 'new' ? 'The link that is there now stops working for everyone who has it.' : 'The link stops working for everyone who has it. You can make another one later, but not the same.'}
      </p>
    {:else}
      <p>Anyone with the link can read your highlights, notes and tags of this document, with its author, source and date. The text of the article is not shown. New highlights and notes show there too.</p>
      <div class="preview">
        {#if preview}
          <p>{preview.link ? 'The title and the address of the original are shown.' : 'The title is shown.'}</p>
          <p class="shown name" dir="auto">{preview.title}</p>
          {#if preview.link}
            <p class="shown">{preview.link}</p>
          {:else if /^\s*https?:/i.test(doc.url ?? '')}
            <p>The address is not shown, because it may hold a key.</p>
          {/if}
        {:else}
          <p role="status">{error ? 'Margin cannot say now what the page shows of the title and the address.' : 'Loading…'}</p>
          {#if error}<button class="btn" onclick={look}>Try again</button>{/if}
        {/if}
      </div>
      {#if link}<ShareLink {link} hint="Copy it now. Margin does not show this link again." />{/if}
      {#if sharedAt}<p role="status">Link made on {longDay(sharedAt)}.</p>{/if}
    {/if}
    {#if error}<div class="err" role="alert">{error}</div>{/if}
    <div class="row">
      {#if asking}
        <button class="btn main" disabled={busy} onclick={() => ask(null)}>Cancel</button>
        {#if asking === 'new'}
          <button class="btn primary" disabled={busy} onclick={make}>Make a new link</button>
        {:else}
          <button class="btn destroy" disabled={busy} onclick={turnOff}>Turn off</button>
        {/if}
      {:else}
        <button class="btn main" disabled={busy} onclick={close}>Close</button>
        {#if sharedAt}
          <button class="btn" disabled={busy} onclick={() => ask('off')}>Turn off</button>
          <button class="btn" disabled={busy || !preview} onclick={() => ask('new')}>Make a new link</button>
        {:else}
          <button class="btn primary" disabled={busy || !preview} onclick={make}>Make a link</button>
        {/if}
      {/if}
    </div>
  </div>
</div>

<style>
  .dialog {
    width: min(480px, calc(100vw - 40px));
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    padding: 20px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  p {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }
  .title {
    color: var(--text);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .preview {
    display: grid;
    gap: 6px;
    justify-items: start;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: 10px;
    font-size: 13px;
  }
  .shown {
    max-width: 100%;
    max-height: 6em;
    overflow-y: auto;
    overflow-wrap: anywhere;
    color: var(--text);
  }
  .name {
    font-weight: 600;
  }
  .err {
    color: var(--danger);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  .destroy {
    background: var(--danger);
    border-color: var(--danger);
    color: var(--danger-ink);
  }
  .destroy:hover:enabled {
    background: var(--danger-hover);
  }
</style>
