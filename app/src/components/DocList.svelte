<script lang="ts">
  import { app, isFilterQuery, LOCATION_LABEL } from '../lib/state.svelte';
  import type { Location } from '../lib/types';
  import { isTyping } from '../lib/util';
  import { Archive, BookmarkPlus, CheckCheck, Clock, Hash, House, Inbox, Pin, RefreshCw, RotateCw, Star, Trash2, Undo2 } from '@lucide/svelte';
  import { api } from '../lib/api';
  import DocRow from './DocRow.svelte';

  let searchInput = $state<HTMLInputElement>();
  let refreshing = $state(false);
  let searchTimer: ReturnType<typeof setTimeout>;

  const v = $derived(app.view);
  const saved = $derived(v.kind === 'view' ? app.views.find((x) => x.id === v.id) : undefined);
  let draftQuery = $state('');
  let nameInput = $state<HTMLInputElement>();

  $effect(() => {
    draftQuery = saved?.query ?? '';
  });

  const sorts = [
    ['saved', 'Newest first'],
    ['oldest', 'Oldest first'],
    ['updated', 'Recently changed'],
    ['opened', 'Recently opened'],
    ['highlighted', 'Recently highlighted'],
    ['shortest', 'Shortest first'],
    ['longest', 'Longest first'],
  ];
  const splitTabs = $derived.by(() => {
    if (saved?.split === 'location') return [['', 'All'], ...app.locations.map((l) => [l, LOCATION_LABEL[l]]), ['feed', 'Feed']];
    if (saved?.split === 'seen') return [['', 'All'], ['unseen', 'Unseen'], ['seen', 'Seen']];
    return [];
  });

  async function saveQuery() {
    if (saved && draftQuery.trim() !== saved.query) await app.updateView(saved.id, { query: draftQuery.trim() });
  }

  async function saveSearchAsView() {
    if (v.kind !== 'search') return;
    if (await app.createView('New view', v.q.trim())) setTimeout(() => nameInput?.select(), 50);
  }

  async function deleteView() {
    if (saved && confirm(`Delete the view "${saved.name}"? Its documents stay in your library.`)) app.removeView(saved.id);
  }

  const title = $derived.by(() => {
    switch (v.kind) {
      case 'library':
        return LOCATION_LABEL[v.location];
      case 'feed':
        if (v.folder) return v.folder;
        return v.feedId ? (app.feeds.find((f) => f.id === v.feedId)?.title ?? 'Feed') : v.unseenOnly ? 'Unseen' : 'All items';
      case 'tag':
        return `#${v.tag}`;
      case 'search':
        return 'Search';
      case 'view':
        return saved?.name ?? 'View';
      case 'trash':
        return 'Trash';
      default:
        return '';
    }
  });
  const eyebrow = $derived(v.kind === 'library' ? 'Library' : v.kind === 'feed' ? (v.folder ? 'Feed folder' : 'Feed') : v.kind === 'tag' ? 'Tag' : v.kind === 'view' ? 'Filtered view' : '');
  const categories = [
    { id: '', label: 'All' },
    { id: 'article', label: 'Articles' },
    { id: 'pdf', label: 'PDFs' },
    { id: 'rss', label: 'RSS' },
  ];
  const moveIcons = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };
  const moveKeys: Record<string, string> = { inbox: '⇧E', later: 'L', shortlist: 'S', archive: 'E' };

  $effect(() => {
    if (v.kind === 'search') searchInput?.focus();
  });

  function onSearch(q: string) {
    app.view = { kind: 'search', q };
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => app.loadDocs(), 180);
  }

  async function refreshFeeds() {
    refreshing = true;
    try {
      const { added } = await api.refreshFeeds();
      app.toast(added ? `${added} new items` : 'No new items');
      await app.loadDocs();
      app.refreshMeta();
    } catch (e) {
      app.error(e);
    } finally {
      refreshing = false;
    }
  }

  async function markAllSeen() {
    await api.markFeedSeen(v.kind === 'feed' ? { feed_id: v.feedId, folder: v.folder } : {});
    app.toast('Marked all as seen');
    app.loadDocs();
    app.refreshMeta();
  }

  async function emptyTrash() {
    if (!confirm('Delete all documents in the Trash? You cannot undo this.')) return;
    await api.emptyTrash();
    app.loadDocs();
    app.refreshMeta();
  }

  function move(to: Location) {
    const doc = app.focused;
    if (doc && !doc.deleted_at && (app.locations.includes(to) || to === 'feed')) app.move(doc, to);
  }

  function onKey(e: KeyboardEvent) {
    if (app.openDocId || app.dialogOpen) return;
    if (isTyping(e)) {
      if (e.key === 'Escape' || e.key === 'ArrowDown' || e.key === 'Enter') (e.target as HTMLElement).blur();
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    const doc = app.focused;
    const key = e.shiftKey && e.key.length === 1 ? `shift+${e.key.toLowerCase()}` : e.key;
    switch (key) {
      case 'j':
      case 'ArrowDown':
        e.preventDefault();
        app.focusIndex = Math.min(app.focusIndex + 1, app.docs.length - 1);
        break;
      case 'k':
      case 'ArrowUp':
        e.preventDefault();
        app.focusIndex = Math.max(app.focusIndex - 1, 0);
        break;
      case 'Enter':
      case 'o':
        e.preventDefault();
        if (doc) app.open(doc);
        break;
      case 'e':
        move('archive');
        break;
      case 'l':
        move('later');
        break;
      case 's':
        move('shortlist');
        break;
      case 'shift+e':
      case 'i':
        move('inbox');
        break;
      case 'f':
        if (doc) app.toggleFavorite(doc);
        break;
      case 'b':
        if (doc) app.bump(doc);
        break;
      case 'm':
        if (doc) app.toggleSeen(doc);
        break;
      case 'shift+m':
        e.preventDefault();
        app.editMetadata(doc);
        break;
      case 'r':
        if (doc?.status === 'failed') app.retry(doc);
        break;
      case '#':
      case 'd':
      case 'Backspace':
        if (doc) app.trash(doc);
        break;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="list card">
  <header>
    <div class="heading">
      {#if eyebrow}<div class="eyebrow">{eyebrow}</div>{/if}
      {#if saved}
        <div class="vname">
          <input class="emoji" value={saved.icon ?? ''} placeholder="🔎" maxlength="4" title="Icon" onchange={(e) => app.updateView(saved.id, { icon: e.currentTarget.value })} />
          <input bind:this={nameInput} class="name" value={saved.name} title="Name" onchange={(e) => app.updateView(saved.id, { name: e.currentTarget.value })} />
        </div>
      {:else}
        <h1>{title}</h1>
      {/if}
    </div>
    {#if v.kind === 'search'}
      <input
        bind:this={searchInput}
        class="input search"
        placeholder="Search the full text, or type a query such as tag:favorite"
        value={v.q}
        oninput={(e) => onSearch(e.currentTarget.value)}
      />
    {/if}
    {#if v.kind === 'search' && v.q.trim() && isFilterQuery(v.q) && !app.listError}
      <button class="btn" onclick={saveSearchAsView}><BookmarkPlus size={14} /> Save as view</button>
    {/if}
    <span class="spacer"></span>
    {#if saved}
      <button class="icon-btn" class:active={saved.pinned} title="Show in the sidebar" onclick={() => app.updateView(saved.id, { pinned: !saved.pinned })}><Pin size={15} /></button>
      <button class="icon-btn" class:active={saved.on_home} title="Show on Home" onclick={() => app.showOnHome(saved, !saved.on_home)}><House size={15} /></button>
      <button class="icon-btn" class:active={saved.show_count} title="Show a count in the sidebar" onclick={() => app.updateView(saved.id, { show_count: !saved.show_count })}><Hash size={15} /></button>
      <button class="icon-btn" title="Delete this view" onclick={deleteView}><Trash2 size={15} /></button>
    {/if}
    {#if v.kind === 'library' || v.kind === 'tag' || v.kind === 'search'}
      <div class="seg">
        {#each categories as c}
          <button
            class:on={app.category === c.id}
            onclick={() => {
              app.category = c.id;
              app.loadDocs();
            }}>{c.label}</button
          >
        {/each}
      </div>
    {/if}
    {#if v.kind === 'feed'}
      <button class="btn" onclick={markAllSeen}><CheckCheck size={14} /> Mark all seen</button>
      <button class="btn" onclick={refreshFeeds} disabled={refreshing}><RefreshCw size={14} /> {refreshing ? 'Refreshing…' : 'Refresh'}</button>
    {/if}
    {#if v.kind === 'trash' && app.docs.length}
      <button class="btn danger" onclick={emptyTrash}><Trash2 size={14} /> Empty Trash</button>
    {/if}
    <span class="n">{app.docs.length}</span>
  </header>

  {#if saved}
    <div class="vbar">
      <input
        class="input query"
        bind:value={draftQuery}
        spellcheck="false"
        placeholder="tag:favorite AND words__lt:1500"
        onkeydown={(e) => e.key === 'Enter' && saveQuery()}
        onblur={saveQuery}
      />
      <select class="input" value={saved.sort} title="Sort" onchange={(e) => app.updateView(saved.id, { sort: e.currentTarget.value })}>
        {#each sorts as [id, label]}<option value={id}>{label}</option>{/each}
      </select>
      <select class="input" value={saved.split} title="Split into tabs" onchange={(e) => app.updateView(saved.id, { split: e.currentTarget.value as 'none' })}>
        <option value="none">No tabs</option>
        <option value="location">Tabs by location</option>
        <option value="seen">Tabs by seen state</option>
      </select>
    </div>
    {#if splitTabs.length}
      <div class="tabs">
        {#each splitTabs as [id, label]}
          <button
            class:on={app.splitTab === id}
            onclick={() => {
              app.splitTab = id;
              app.loadDocs();
            }}>{label}</button
          >
        {/each}
      </div>
    {/if}
  {/if}

  <div class="rows">
    {#each app.docs as doc, i (doc.id)}
      <div class="wrap">
        <DocRow {doc} focused={i === app.focusIndex} onopen={() => app.open(doc)} onfocus={() => (app.focusIndex = i)} />
        {#if i === app.focusIndex}
          <div class="actions">
            {#if doc.status === 'failed' && !doc.deleted_at}
              <button class="icon-btn" title="Retry (R)" onclick={() => app.retry(doc)}><RotateCw size={15} /></button>
            {/if}
            {#if doc.deleted_at}
              <button class="icon-btn" title="Restore" onclick={() => app.restore(doc)}><Undo2 size={15} /></button>
            {:else}
              {#each app.locations.filter((l) => l !== doc.location) as loc}
                {@const Icon = moveIcons[loc]}
                <button class="icon-btn" title="Move to {LOCATION_LABEL[loc]} ({moveKeys[loc]})" onclick={() => app.move(doc, loc)}><Icon size={15} /></button>
              {/each}
            {/if}
            <button class="icon-btn" title="Delete (#)" onclick={() => app.trash(doc)}><Trash2 size={15} /></button>
          </div>
        {/if}
      </div>
    {:else}
      {#if app.listError}
        <div class="empty">
          <strong>This query has a problem</strong>
          <span class="qerr">{app.listError}</span>
          <button class="btn" onclick={() => app.navigate({ kind: 'views' })}>See the query reference</button>
        </div>
      {:else if !app.loading}
        <div class="empty">
          {#if v.kind === 'view'}
            <strong>No documents match this view</strong>
            <span>Change the query above, or save more documents.</span>
          {:else if v.kind === 'search'}
            <strong>{v.q ? 'No results' : 'Search your library'}</strong>
            <span>{v.q ? 'Try other words.' : 'Type to search titles, authors and the full text.'}</span>
          {:else if v.kind === 'feed'}
            <strong>Nothing new</strong>
            <span>Subscribe to a feed to see new items here.</span>
            <button class="btn" onclick={() => app.navigate({ kind: 'feeds' })}>Manage feeds</button>
          {:else if v.kind === 'trash'}
            <strong>The Trash is empty</strong>
          {:else}
            <strong>Nothing here</strong>
            <span>Press <kbd>A</kbd> to add a link, or drop a PDF on the window.</span>
          {/if}
        </div>
      {/if}
    {/each}
  </div>
</div>

<style>
  .list {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 14px 18px 12px;
    border-bottom: 1px solid var(--border);
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
    white-space: nowrap;
  }
  .vname {
    display: flex;
    align-items: center;
    gap: 2px;
    margin: -3px 0 -4px -6px;
  }
  .vname input {
    height: 30px;
    background: none;
    border: 1px solid transparent;
    border-radius: 7px;
    outline: none;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
    padding: 0 5px;
  }
  .vname input:hover,
  .vname input:focus {
    border-color: var(--border-strong);
    background: rgba(4, 9, 16, 0.5);
  }
  .vname .emoji {
    width: 38px;
    text-align: center;
  }
  .vname .name {
    width: 260px;
  }
  .vbar {
    display: flex;
    gap: 8px;
    padding: 10px 18px;
    border-bottom: 1px solid var(--border);
  }
  .vbar .query {
    flex: 1;
    font-family: var(--mono);
    font-size: 12.5px;
  }
  .vbar select {
    width: auto;
    padding-right: 6px;
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 8px 18px 0;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    padding: 4px 10px 8px;
    font-weight: 620;
    color: var(--muted);
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
  }
  .tabs button.on {
    color: var(--text);
    border-color: var(--accent);
  }
  .qerr {
    font-family: var(--mono);
    font-size: 12.5px;
    color: var(--danger);
  }
  .search {
    flex: 1 1 320px;
    max-width: 560px;
    margin-left: 10px;
  }
  .spacer {
    flex: 1;
  }
  .n {
    min-width: 28px;
    text-align: right;
    color: var(--faint);
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  .seg {
    display: flex;
    padding: 2px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
    background: rgba(4, 9, 16, 0.45);
  }
  .seg button {
    height: 24px;
    padding: 0 10px;
    border-radius: 6px;
    color: var(--muted);
    font-weight: 600;
    font-size: 12px;
  }
  .seg button.on {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .rows {
    flex: 1;
    overflow-y: auto;
    padding: 8px;
  }
  .wrap {
    position: relative;
  }
  .actions {
    position: absolute;
    right: 10px;
    top: 50%;
    transform: translateY(-50%);
    display: flex;
    gap: 2px;
    padding: 3px;
    border-radius: 9px;
    background: #14213a;
    border: 1px solid var(--border-strong);
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.4);
  }
</style>
