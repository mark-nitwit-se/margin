<script lang="ts">
  import { onMount } from 'svelte';
  import { Download } from '@lucide/svelte';
  import { api, isSessionError, isTauri } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { ExportCounts, ExportKind } from '../lib/types';
  import { documents, download, fileSize, focusAfterKey } from '../lib/util';

  /** Empty until the server answers. */
  let counts = $state<ExportCounts | null>(null);
  let countsError = $state('');
  let loading = $state(false);
  let asking = $state<ExportKind | null>(null);
  let failed = $state<{ what: ExportKind; message: string } | null>(null);
  let section: HTMLElement;

  const plural = (n: number, one: string) => `${n.toLocaleString('en')} ${n === 1 ? one : `${one}s`}`;

  /** `about` says what is in the export. Without numbers, because the server did not give them, it says what it can have. */
  const rows = $derived.by<{ what: ExportKind; name: string; empty: boolean; about: string }[]>(() => {
    const c = counts;
    return [
      {
        what: 'documents',
        name: 'Documents',
        empty: c?.documents === 0,
        about: c?.documents === 0 ? 'Your library has no documents.' : `${c ? documents(c.documents) : 'Your documents'} with tags and notes, as a CSV file. Without the Feed and the Trash.`,
      },
      {
        what: 'feeds',
        name: 'Feeds',
        empty: c?.feeds === 0,
        about: c?.feeds === 0 ? 'You have no feeds.' : `${c ? plural(c.feeds, 'feed') : 'Your feeds'} with folders, as an OPML file for any feed reader.`,
      },
      {
        what: 'highlights',
        name: 'Highlights',
        empty: c?.highlight_documents === 0,
        about:
          c?.highlight_documents === 0
            ? 'You have no highlights or notes.'
            : `${!c ? 'Your highlights and notes' : `${c.highlights ? `${plural(c.highlights, 'highlight')} and your notes` : 'Your notes'}, from ${documents(c.highlight_documents)}`}, as Markdown files in a ZIP file.`,
      },
      {
        what: 'files',
        name: 'Uploaded files',
        empty: c?.files === 0,
        about: c?.files === 0 ? 'You have no uploaded files.' : `${c ? `${plural(c.files, 'PDF')} (${fileSize(c.files_size)})` : 'Your PDFs'} in a ZIP file.`,
      },
    ];
  });

  onMount(load);

  async function load() {
    loading = true;
    try {
      counts = await api.exports();
      countsError = '';
    } catch (e) {
      if (!isSessionError(e)) countsError = (e as Error).message;
    } finally {
      loading = false;
    }
  }

  // The command palette and the Import screen open Settings at this section.
  $effect(() => {
    if (app.view.kind === 'settings' && app.view.section === 'export') section.scrollIntoView({ block: 'start' });
  });

  async function start(e: MouseEvent, what: ExportKind) {
    const button = e.currentTarget as HTMLElement;
    asking = what;
    failed = null;
    try {
      await download(await api.exportUrl(what));
      if (isTauri) app.toast('The download is in your browser');
    } catch (err) {
      // The opener of the app gives a text, not an error.
      if (!isSessionError(err)) failed = { what, message: err instanceof Error ? err.message : String(err) };
    } finally {
      asking = null;
      focusAfterKey(e, () => button);
    }
  }
</script>

<section bind:this={section}>
  <div class="eyebrow">Export</div>
  <p>Take your library with you, in formats that other apps read.</p>
  {#if countsError}
    <div class="failed">
      <span class="err" role="alert">{countsError}</span>
      <button class="btn" disabled={loading} onclick={load}>Try again</button>
    </div>
  {/if}
  <ul>
    {#each rows as r (r.what)}
      <li>
        <div class="about">
          <b>{r.name}</b>
          <span>{counts || countsError ? r.about : '…'}</span>
          {#if failed?.what === r.what}<span class="err" role="alert">{failed.message}</span>{/if}
        </div>
        <button class="btn" aria-label={`Download: ${r.name}`} disabled={r.empty || (!counts && !countsError) || asking !== null} onclick={(e) => start(e, r.what)}>
          <Download size={14} />
          {asking === r.what ? 'Asking…' : 'Download'}
        </button>
      </li>
    {/each}
  </ul>
</section>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 52px;
    padding: 10px 14px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .about {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    overflow-wrap: anywhere;
  }
  .about span {
    font-size: 12px;
    line-height: 1.45;
    color: var(--muted);
  }
  .failed {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 12px;
    margin-bottom: 12px;
  }
  .err,
  .about .err {
    color: var(--danger);
  }
</style>
