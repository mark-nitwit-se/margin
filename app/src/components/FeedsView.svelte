<script lang="ts">
  import { api } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { app } from '../lib/state.svelte';
  import type { Feed, FeedFolder } from '../lib/types';
  import { relativeDate } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { Folder, Rss, Trash2 } from '@lucide/svelte';

  let url = $state('');
  let busy = $state(false);

  async function add(e: Event) {
    e.preventDefault();
    if (!url.trim() || busy) return;
    busy = true;
    try {
      app.feeds = await api.addFeed(url.trim());
      url = '';
      app.toast('Subscribed');
      app.refreshMeta();
    } catch (err) {
      app.error(err);
    } finally {
      busy = false;
    }
  }

  /** What the open name field is for: a new folder for a feed, or a new name for a folder. */
  let naming = $state<{ feed: string } | { folder: string } | null>(null);
  let name = $state('');
  let savingName = $state(false);
  /** A rename to the name of another folder waits for a yes, because nothing can split the two again. */
  let merging = $state<{ from: string; to: string } | null>(null);

  function startNaming(what: { feed: string } | { folder: string }) {
    naming = what;
    name = 'folder' in what ? what.folder : '';
  }

  async function saveName(e: Event) {
    e.preventDefault();
    const to = name.trim();
    if (!naming || !to || savingName) return;
    if ('folder' in naming && to !== naming.folder && app.folders.some((f) => f.name === to)) {
      merging = { from: naming.folder, to };
      return;
    }
    savingName = true;
    try {
      if ('feed' in naming) app.setFeeds(await api.updateFeed(naming.feed, { folder: to }));
      else if (to !== naming.folder) await app.renameFolder(naming.folder, to);
      naming = null;
    } catch (err) {
      app.error(err);
    } finally {
      savingName = false;
    }
  }

  async function chooseFolder(feed: Feed, select: HTMLSelectElement) {
    if (select.value === 'new') return startNaming({ feed: feed.id });
    try {
      app.setFeeds(await api.updateFeed(feed.id, { folder: select.value.slice(1) }));
    } catch (err) {
      select.value = `:${feed.folder ?? ''}`;
      app.error(err);
    }
  }

  /** The feeds that go away just now. Changes that wait have to go first, which can take some seconds. */
  let removing = $state<string[]>([]);

  async function remove(id: string, title: string) {
    if (removing.includes(id) || !connection.mayChange() || !confirm(`Unsubscribe from "${title}"? Its items in the Feed go away. Items that you moved to the Library stay.`)) return;
    removing.push(id);
    try {
      app.setFeeds(await api.removeFeed(id));
    } catch (err) {
      return app.error(err);
    } finally {
      removing = removing.filter((r) => r !== id);
    }
    app.refreshMeta();
  }
</script>

{#snippet nameForm(label: string)}
  <form class="name" onsubmit={saveName}>
    <input
      class="input"
      bind:value={name}
      aria-label={label}
      placeholder={label}
      spellcheck="false"
      {@attach (el) => {
        // WebKit does not focus the field on select().
        el.focus();
        el.select();
      }}
      onkeydown={(e) => e.key === 'Escape' && (naming = null)}
    />
    <button class="btn" disabled={savingName || !name.trim()}>Save</button>
    <button type="button" class="btn" onclick={() => (naming = null)}>Cancel</button>
  </form>
{/snippet}

{#snippet folderHead(folder: FeedFolder)}
  <div class="folder">
    <Folder size={14} />
    {#if naming && 'folder' in naming && naming.folder === folder.name}
      {@render nameForm('Name of the folder')}
    {:else}
      <b>{folder.name}</b>
      {#if folder.unseen}<span class="chip">{folder.unseen} unseen</span>{/if}
      <button class="btn" aria-label={`Rename ${folder.name}`} onclick={() => startNaming({ folder: folder.name })}>Rename</button>
    {/if}
  </div>
{/snippet}

{#snippet feedRow(feed: Feed)}
  <div class="row">
    <div class="ic"><Rss size={15} /></div>
    <button class="info" onclick={() => app.navigate({ kind: 'feed', feedId: feed.id, unseenOnly: false })}>
      <b>{feed.title}</b>
      <span class={[feed.last_error && 'err']}>{feed.last_error ?? feed.url}</span>
    </button>
    {#if feed.unseen}<span class="chip">{feed.unseen} unseen</span>{/if}
    <span class="when">{feed.last_fetched_at ? `Updated ${relativeDate(feed.last_fetched_at)}` : ''}</span>
    {#if naming && 'feed' in naming && naming.feed === feed.id}
      {@render nameForm('Name of the new folder')}
    {:else}
      <!-- The colon keeps the name of a folder apart from the other choices. -->
      <select class="input pick" title="Folder" aria-label={`Folder of ${feed.title}`} value={`:${feed.folder ?? ''}`} onchange={(e) => chooseFolder(feed, e.currentTarget)}>
        <option value=":">No folder</option>
        {#each app.folders as folder (folder.name)}<option value={`:${folder.name}`}>{folder.name}</option>{/each}
        <option value="new">New folder…</option>
      </select>
    {/if}
    <button class="icon-btn" title={removing.includes(feed.id) ? 'Unsubscribing…' : 'Unsubscribe'} disabled={removing.includes(feed.id)} onclick={() => remove(feed.id, feed.title)}><Trash2 size={15} /></button>
  </div>
{/snippet}

<div class="view card">
  <header>
    <div class="eyebrow screen-title">Feed</div>
    <h1 class="screen-title">Manage feeds</h1>
  </header>
  <form class="add" onsubmit={add}>
    <input class="input" bind:value={url} placeholder="Feed or site address, for example https://example.com" spellcheck="false" />
    <button class="btn primary" disabled={busy || !url.trim()}>{busy ? 'Looking…' : 'Subscribe'}</button>
    <button type="button" class="btn" title="Import the subscriptions of another feed reader" onclick={() => app.openImport()}>Import OPML</button>
  </form>
  <div class="rows">
    {#each app.folders as folder (folder.name)}
      {@render folderHead(folder)}
      {#each folder.feeds as feed (feed.id)}
        {@render feedRow(feed)}
      {/each}
    {/each}
    {#if app.folders.length && app.feedsWithoutFolder.length}
      <div class="folder"><b>No folder</b></div>
    {/if}
    {#each app.feedsWithoutFolder as feed (feed.id)}
      {@render feedRow(feed)}
    {/each}
    {#if !app.feeds.length}
      <div class="empty">
        <strong>No subscriptions</strong>
        <span>Paste the address of a site or of its RSS feed. Margin finds the feed for you.</span>
      </div>
    {/if}
  </div>
</div>

{#if merging}
  <ConfirmDialog
    title="Put two folders together"
    action="Put together"
    onconfirm={async () => {
      await app.renameFolder(merging!.from, merging!.to);
      naming = null;
    }}
    onclose={() => (merging = null)}
  >
    <p>There is a folder “{merging.to}” already. The feeds of “{merging.from}” go in it, and “{merging.from}” goes away.</p>
  </ConfirmDialog>
{/if}

<style>
  .view {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  header {
    padding: 14px 18px 4px;
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  .add {
    display: flex;
    gap: 8px;
    padding: 12px 18px 14px;
    border-bottom: 1px solid var(--border);
  }
  .add .btn {
    height: 34px;
  }
  .rows {
    flex: 1;
    overflow-y: auto;
    padding: 8px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 9px 10px;
    border-radius: 10px;
  }
  .row:hover {
    background: var(--panel-hover);
  }
  .folder {
    display: flex;
    align-items: center;
    gap: 9px;
    min-height: 42px;
    padding: 8px 10px 0;
    color: var(--muted);
  }
  .folder b {
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .folder :global(svg) {
    flex: none;
  }
  .name {
    display: flex;
    gap: 6px;
    flex: none;
    width: 340px;
  }
  .name .btn {
    height: 34px;
  }
  .pick {
    width: 150px;
    flex: none;
  }
  .ic {
    width: 32px;
    height: 32px;
    display: grid;
    place-items: center;
    border-radius: 8px;
    color: var(--accent);
    background: var(--accent-soft);
  }
  .info {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    text-align: left;
  }
  .info span {
    color: var(--faint);
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .info .err {
    color: var(--danger);
  }
  .when {
    color: var(--faint);
    font-size: 12px;
  }
  /* The folder of a feed goes below its name. */
  @media (max-width: 1050px) {
    .row {
      flex-wrap: wrap;
      justify-content: flex-end;
      gap: 8px 12px;
    }
    .info {
      flex-basis: calc(100% - 140px);
    }
    .info b {
      overflow-wrap: anywhere;
    }
    .name {
      flex: 0 1 340px;
      min-width: 0;
    }
    .name .btn {
      flex: none;
    }
    .name .input {
      min-width: 0;
    }
  }
  @media (max-width: 760px) {
    header {
      padding: 0;
    }
    .add {
      flex-wrap: wrap;
      padding: 12px;
    }
    .info {
      flex-basis: calc(100% - 60px);
    }
    .folder .name {
      flex: 1;
      width: auto;
    }
    .pick {
      flex: 1;
      min-width: 0;
    }
    .when {
      display: none;
    }
  }
</style>
