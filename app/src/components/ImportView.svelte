<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api } from '../lib/api';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import type { ImportRecord, ImportSummary, Location } from '../lib/types';
  import { fileSize, relativeDate } from '../lib/util';
  import { FileUp, ListFilter, RotateCw, Trash2 } from '@lucide/svelte';

  const sources: [string, string][] = [
    ['Margin', 'Settings, then Export: the documents as CSV and the feeds as OPML. Margin reads the pages from the web again.'],
    ['Pocket', 'The ZIP file from the Pocket export, a CSV file from it, or an older ril_export.html.'],
    ['Instapaper', 'Settings, then Export: download the CSV file.'],
    ['Raindrop.io', 'Settings, then Export: choose CSV.'],
    ['Readwise Reader', 'Command palette, then Generate CSV export. Choose the ZIP file with the content of your library together with it, and Margin takes the pages and PDFs from there. Feed items and books are left out.'],
    ['Feed readers', 'Feedly, Inoreader, NetNewsWire and others: export your subscriptions as OPML.'],
    ['Browsers', 'Export your bookmarks as an HTML file.'],
    ['Other apps', 'A CSV file with a url column, or a text file with one link on each line.'],
  ];

  /** The limits of the server. An upload that it would refuse does not have to start. */
  const MAX_FILE = 50 * 1024 * 1024;
  const MAX_CONTENT = 2 * 1024 * 1024 * 1024;

  let fileInput = $state<HTMLInputElement>();
  let file = $state<File | null>(null);
  /** The ZIP file with the content of a Readwise Reader export. */
  let content = $state<File | null>(null);
  let summary = $state<ImportSummary | null>(null);
  let location = $state<Location>(app.saveLocation);
  let busy = $state(false);
  let importing = $state(false);
  let error = $state('');
  let over = $state(false);

  const n = (x: number) => x.toLocaleString();
  const plural = (x: number, one: string, many = `${one}s`) => `${n(x)} ${x === 1 ? one : many}`;

  onMount(() => {
    app.loadImports();
  });

  // Files dropped on the window while the app shows any screen arrive here.
  $effect(() => {
    const files = app.importFiles;
    if (files.length) {
      app.importFiles = [];
      untrack(() => choose(files));
    }
  });

  const named = (f: File, ending: string) => f.name.toLowerCase().endsWith(ending);

  /** One export file, or the CSV and the ZIP file of Readwise Reader. */
  function choose(files: File[]) {
    if (!files.length) return;
    if (importing) {
      app.toast('Wait until the import is finished');
      return;
    }
    const csv = files.find((f) => named(f, '.csv'));
    const zip = files.find((f) => named(f, '.zip'));
    cancel();
    if (files.length === 2 && csv && zip) {
      if (zip.size > MAX_CONTENT) error = `This ZIP file is too large (${fileSize(zip.size)}). Margin accepts files with content up to 2 GB.`;
      else review(csv, zip);
    } else if (files.length > 1) {
      error = 'Choose one file. Only the CSV and the ZIP file of Readwise Reader go together.';
    } else if (zip && zip.size > MAX_FILE) {
      error = 'This ZIP file is too large for a list of links. If it has the content of Readwise Reader, choose it together with the CSV export.';
    } else review(files[0]);
  }

  async function review(f: File, zip: File | null = null) {
    file = f;
    content = zip;
    summary = null;
    error = '';
    busy = true;
    try {
      const found = await api.importFile(f, { location, locations: app.locations, dryRun: true });
      if (zip && found.format !== 'readwise') error = 'A ZIP file with content only goes together with the CSV export of Readwise Reader.';
      else summary = found;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
  }

  // The sample shows where unread links go, so it follows the choice of location.
  async function changeLocation(loc: Location) {
    location = loc;
    if (file && summary) await review(file, content);
  }

  function cancel() {
    file = null;
    content = null;
    summary = null;
    error = '';
  }

  async function run() {
    if (!file || !summary || busy) return;
    busy = importing = true;
    try {
      const done = await api.importFile(file, { location, locations: app.locations, dryRun: false, content });
      const parts = [done.links ? plural(done.links, 'link') : '', done.feeds ? plural(done.feeds, 'feed') : ''].filter(Boolean);
      app.toast(`Imported ${parts.join(' and ') || 'nothing new'}${done.with_content ? `, ${n(done.with_content)} from the ZIP file` : ''}`);
      cancel();
      await app.loadImports();
      app.refreshMeta();
      app.revision++;
    } catch (e) {
      error = (e as Error).message;
      // An import that stopped halfway has stored its first links.
      app.loadImports();
      app.refreshMeta();
      app.revision++;
    } finally {
      busy = importing = false;
    }
  }

  const action = $derived.by(() => {
    if (!summary) return '';
    const parts = [summary.links ? plural(summary.links, 'link') : '', summary.feeds ? plural(summary.feeds, 'feed') : ''].filter(Boolean);
    return parts.length ? `Import ${parts.join(' and ')}` : 'Nothing to import';
  });

  function onDrop(e: DragEvent) {
    e.preventDefault();
    e.stopPropagation();
    over = false;
    choose(Array.from(e.dataTransfer?.files ?? []));
  }

  async function retryFailed(r: ImportRecord) {
    try {
      const { retried } = await api.retryImportFailed(r.id);
      app.toast(`Trying ${plural(retried, 'link')} again`);
      await app.loadImports();
      app.refreshMeta();
    } catch (e) {
      app.error(e);
    }
  }

  async function deleteFailed(r: ImportRecord) {
    if (!confirm(`Delete the ${plural(r.failed, 'link')} of this import that Margin could not read? You cannot undo this.`)) return;
    try {
      const { deleted } = await api.deleteImportFailed(r.id);
      app.toast(`Deleted ${plural(deleted, 'link')}`);
      await app.loadImports();
      app.refreshMeta();
      app.revision++;
    } catch (e) {
      app.error(e);
    }
  }

  const pct = (part: number, r: ImportRecord) => {
    const total = r.ready + r.failed + r.processing;
    return total ? (part / total) * 100 : 0;
  };
</script>

<div class="view card">
  <header>
    <div class="eyebrow screen-title">Library</div>
    <h1 class="screen-title">Import</h1>
    <p>Bring your saved links and feed subscriptions from another app. Margin adds them at once and reads the pages in the background. <button class="link" onclick={() => app.navigate({ kind: 'settings', section: 'export' })}>Export is in Settings.</button></p>
  </header>
  <div class="body">
    {#if !file}
      <div
        class="zone {over ? 'over' : ''}"
        role="region"
        aria-label="Drop an export file"
        ondragover={(e) => {
          e.preventDefault();
          e.stopPropagation();
          over = true;
        }}
        ondragleave={() => (over = false)}
        ondrop={onDrop}
      >
        <FileUp size={22} />
        <strong>Drop an export file here</strong>
        <button class="btn primary" onclick={() => fileInput?.click()}>Choose files</button>
        {#if error}<div class="err">{error}</div>{/if}
      </div>
      <input
        bind:this={fileInput}
        type="file"
        multiple
        accept=".zip,.csv,.html,.htm,.opml,.xml,.txt,text/csv,text/plain,text/html,application/zip"
        hidden
        onchange={(e) => {
          const files = Array.from(e.currentTarget.files ?? []);
          e.currentTarget.value = '';
          choose(files);
        }}
      />
      <h2>Supported sources</h2>
      <table class="stack">
        <tbody>
          {#each sources as [name, how]}
            <tr><td>{name}</td><td>{how}</td></tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <section class="review">
        <div class="file">
          <span class="chip">{summary?.label ?? 'Reading'}</span>
          <span class="name">{file.name}</span>
        </div>
        {#if content}
          <div class="file">
            <span class="chip">Content</span>
            <span class="name">{content.name}, {fileSize(content.size)}</span>
          </div>
        {/if}
        {#if error}
          <div class="err">{error}</div>
          <div class="buttons"><button class="btn" onclick={cancel}>Choose another file</button></div>
        {:else if !summary}
          <div class="muted">Reading the file…</div>
        {:else}
          <div class="stats">
            {#if summary.links || !summary.feeds}
              <div class="stat"><b>{n(summary.links)}</b><span>{summary.links === 1 ? 'link' : 'links'} to add</span></div>
            {/if}
            {#if summary.feeds}
              <div class="stat"><b>{n(summary.feeds)}</b><span>{summary.feeds === 1 ? 'feed' : 'feeds'} to subscribe to</span></div>
            {/if}
          </div>
          <ul class="notes">
            {#if content}<li>Pages and PDFs come from the ZIP file. Margin reads links that are not in it from the web.</li>{/if}
            {#if summary.archived}<li>{plural(summary.archived, 'link')} {summary.archived === 1 ? 'goes' : 'go'} to the Archive, as in the file.</li>{/if}
            {#if summary.existing_links}<li>{plural(summary.existing_links, 'link')} {summary.existing_links === 1 ? 'is' : 'are'} in Margin already. Margin leaves {summary.existing_links === 1 ? 'it' : 'them'} as {summary.existing_links === 1 ? 'it is' : 'they are'}.</li>{/if}
            {#if summary.existing_feeds}<li>You subscribe to {plural(summary.existing_feeds, 'feed')} already.</li>{/if}
            {#if summary.duplicates}<li>{plural(summary.duplicates, 'row')} {summary.duplicates === 1 ? 'repeats' : 'repeat'} an earlier row of the file.</li>{/if}
            {#if summary.invalid}<li>{plural(summary.invalid, 'row')} {summary.invalid === 1 ? 'has' : 'have'} no valid web address and {summary.invalid === 1 ? 'is' : 'are'} skipped.</li>{/if}
            {#if summary.ignored}<li>{plural(summary.ignored, 'feed item or book', 'feed items and books')} {summary.ignored === 1 ? 'is' : 'are'} skipped.</li>{/if}
          </ul>

          {#if summary.sample.length}
            <div class="eyebrow">First links</div>
            <div class="sample">
              {#each summary.sample as s}
                <div class="srow">
                  <div class="stitle">{s.title ?? s.url}</div>
                  <div class="smeta">
                    <span class="url">{s.url}</span>
                    {#each s.tags as t}<span class="tag">{t}</span>{/each}
                    <span class="loc">{LOCATION_LABEL[s.location]}</span>
                  </div>
                </div>
              {/each}
            </div>
          {/if}
          {#if summary.sample_feeds.length}
            <div class="eyebrow">First feeds</div>
            <div class="sample">
              {#each summary.sample_feeds as f}
                <div class="srow">
                  <div class="stitle">{f.title ?? f.url}</div>
                  <div class="smeta">
                    <span class="url">{f.url}</span>
                    {#if f.folder}<span class="tag">{f.folder}</span>{/if}
                  </div>
                </div>
              {/each}
            </div>
          {/if}

          {#if summary.links}
            <label class="where">
              <span>Put unread links in</span>
              <select class="input" value={location} onchange={(e) => changeLocation(e.currentTarget.value as Location)} disabled={busy}>
                {#each app.locations as loc}<option value={loc}>{LOCATION_LABEL[loc]}</option>{/each}
              </select>
            </label>
          {/if}
          <div class="buttons">
            <button class="btn primary" onclick={run} disabled={busy || (!summary.links && !summary.feeds)}>{importing ? (content ? 'Uploading…' : 'Importing…') : action}</button>
            <button class="btn" onclick={cancel} disabled={busy}>Cancel</button>
          </div>
        {/if}
      </section>
    {/if}

    {#if app.imports.length}
      <h2>Past imports</h2>
      <div class="history">
        {#each app.imports as r (r.id)}
          <div class="hrow">
            <div class="hhead">
              <b>{r.label}</b>
              <span class="hname">{r.filename ?? ''}</span>
              <span class="when">{relativeDate(r.created_at)}</span>
            </div>
            {#if r.ready + r.failed + r.processing > 0}
              <div class="bar" title="{n(r.ready)} ready, {n(r.failed)} failed, {n(r.processing)} still reading">
                <span class="ok" style="width: {pct(r.ready, r)}%"></span>
                <span class="bad" style="width: {pct(r.failed, r)}%"></span>
              </div>
            {/if}
            <div class="hfoot">
              <span class="counts">
                {#if r.ready + r.failed + r.processing > 0}
                  {n(r.ready)} ready{#if r.failed}<span class="sep">·</span><span class="red">{n(r.failed)} failed</span>{/if}{#if r.processing}<span class="sep">·</span>{n(r.processing)} still reading{/if}{#if r.feeds}<span class="sep">·</span>{/if}
                {:else if r.links}
                  {plural(r.links, 'link')} imported. None are left in the library.{#if r.feeds}<span class="sep">·</span>{/if}
                {/if}
                {#if r.feeds}{plural(r.feeds, 'feed')} subscribed{/if}
              </span>
              <span class="spacer"></span>
              {#if r.ready + r.failed + r.processing > 0}
                <button class="btn" onclick={() => app.navigate({ kind: 'search', q: `import:${r.id}` })}><ListFilter size={14} /> Show</button>
              {/if}
              {#if r.failed}
                <button class="btn" onclick={() => retryFailed(r)}><RotateCw size={14} /> Retry failed</button>
                <button class="btn danger" onclick={() => deleteFailed(r)}><Trash2 size={14} /> Delete failed</button>
              {/if}
            </div>
          </div>
        {/each}
      </div>
    {/if}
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
    padding: 14px 20px 12px;
    border-bottom: 1px solid var(--border);
  }
  h1 {
    margin: 0 0 4px;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  h2 {
    margin: 26px 0 8px;
    font-size: 14px;
  }
  header p {
    margin: 0;
    color: var(--muted);
    line-height: 1.6;
    max-width: 760px;
  }
  .link {
    color: var(--accent);
  }
  .link:hover {
    text-decoration: underline;
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: 16px 20px 40px;
    max-width: 820px;
  }
  .zone {
    display: grid;
    justify-items: center;
    gap: 10px;
    padding: 34px 20px;
    border: 1.5px dashed var(--border-strong);
    border-radius: var(--radius);
    color: var(--muted);
    background: var(--well-soft);
    transition: border-color 0.12s, background 0.12s;
  }
  .zone.over {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
  }
  .zone strong {
    color: var(--text);
    font-size: 14px;
  }
  table {
    border-collapse: collapse;
  }
  td {
    padding: 7px 16px 7px 0;
    border-top: 1px solid var(--border);
    vertical-align: top;
    color: var(--muted);
    line-height: 1.5;
  }
  td:first-child {
    white-space: nowrap;
    color: var(--text);
    font-weight: 600;
  }
  .review {
    display: grid;
    gap: 14px;
    padding: 16px 18px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--well);
  }
  .file {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .name {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .muted {
    color: var(--muted);
  }
  .err {
    color: var(--danger);
    line-height: 1.5;
  }
  .stats {
    display: flex;
    gap: 28px;
  }
  .stat {
    display: grid;
    gap: 2px;
  }
  .stat b {
    font-size: 26px;
    font-weight: 720;
    letter-spacing: -0.02em;
    font-variant-numeric: tabular-nums;
  }
  .stat span {
    color: var(--muted);
    font-size: 12.5px;
  }
  .notes {
    margin: 0;
    padding-left: 18px;
    color: var(--muted);
    line-height: 1.6;
  }
  .notes:empty {
    display: none;
  }
  .sample {
    display: grid;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    margin-top: -6px;
  }
  .srow {
    padding: 7px 10px;
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .srow + .srow {
    border-top: 1px solid var(--border);
  }
  .stitle {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .smeta {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--faint);
    min-width: 0;
  }
  .url {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
    flex: 0 1 auto;
  }
  .tag,
  .loc {
    flex: none;
    padding: 0 6px;
    border-radius: 999px;
    border: 1px solid var(--border-strong);
    color: var(--muted);
    font-size: 11px;
  }
  .loc {
    margin-left: auto;
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .where {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--muted);
  }
  .where select {
    width: auto;
    min-width: 140px;
  }
  .buttons {
    display: flex;
    gap: 8px;
  }
  .history {
    display: grid;
    gap: 8px;
  }
  .hrow {
    display: grid;
    gap: 8px;
    padding: 12px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  .hhead {
    display: flex;
    align-items: baseline;
    gap: 10px;
    min-width: 0;
  }
  .hname {
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
    min-width: 0;
  }
  .when {
    color: var(--faint);
    font-size: 12px;
  }
  .bar {
    display: flex;
    height: 6px;
    border-radius: 999px;
    overflow: hidden;
    background: var(--button-hover);
  }
  .bar span {
    transition: width 0.4s ease;
  }
  .bar .ok {
    background: var(--ok);
  }
  .bar .bad {
    background: var(--danger);
  }
  .hfoot {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .sep {
    margin: 0 6px;
    color: var(--faint);
  }
  .red {
    color: var(--danger);
  }
  .spacer {
    flex: 1;
  }
  @media (max-width: 760px) {
    header {
      padding: 10px 14px;
    }
    .body {
      padding: 14px 14px 30px;
    }
    .review {
      padding: 14px 12px;
    }
    .srow {
      overflow: hidden;
    }
    .where,
    .buttons,
    .hfoot {
      flex-wrap: wrap;
    }
  }
</style>
