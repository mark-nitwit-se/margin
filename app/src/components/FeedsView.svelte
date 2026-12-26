<script lang="ts">
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { relativeDate } from '../lib/util';
  import { Rss, Trash2 } from '@lucide/svelte';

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

  async function remove(id: string, title: string) {
    if (!confirm(`Unsubscribe from "${title}"? Its items in the Feed go away. Items that you moved to the Library stay.`)) return;
    app.feeds = await api.removeFeed(id);
    app.refreshMeta();
  }
</script>

<div class="view card">
  <header>
    <div class="eyebrow">Feed</div>
    <h1>Manage feeds</h1>
  </header>
  <form onsubmit={add}>
    <input class="input" bind:value={url} placeholder="Feed or site address, for example https://example.com" spellcheck="false" />
    <button class="btn primary" disabled={busy || !url.trim()}>{busy ? 'Looking…' : 'Subscribe'}</button>
    <button type="button" class="btn" title="Import the subscriptions of another feed reader" onclick={() => app.openImport()}>Import OPML</button>
  </form>
  <div class="rows">
    {#each app.feeds as feed (feed.id)}
      <div class="row">
        <div class="ic"><Rss size={15} /></div>
        <button class="info" onclick={() => app.navigate({ kind: 'feed', feedId: feed.id, unseenOnly: false })}>
          <b>{feed.title}</b>
          <span class:err={feed.last_error}>{feed.last_error ?? feed.url}</span>
        </button>
        {#if feed.unseen}<span class="chip">{feed.unseen} unseen</span>{/if}
        <span class="when">{feed.last_fetched_at ? `Updated ${relativeDate(feed.last_fetched_at)}` : ''}</span>
        <button class="icon-btn" title="Unsubscribe" onclick={() => remove(feed.id, feed.title)}><Trash2 size={15} /></button>
      </div>
    {:else}
      <div class="empty">
        <strong>No subscriptions</strong>
        <span>Paste the address of a site or of its RSS feed. Margin finds the feed for you.</span>
      </div>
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
    padding: 14px 18px 4px;
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  form {
    display: flex;
    gap: 8px;
    padding: 12px 18px 14px;
    border-bottom: 1px solid var(--border);
  }
  form .btn {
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
</style>
