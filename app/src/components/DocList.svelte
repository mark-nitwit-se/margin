<script lang="ts">
  import { untrack } from 'svelte';
  import { connection } from '../lib/connection.svelte';
  import { app, isFilterQuery, LOCATION_LABEL, NO_TOPIC } from '../lib/state.svelte';
  import type { Location } from '../lib/types';
  import { isTyping } from '../lib/util';
  import { Archive, ArrowUpToLine, BookmarkPlus, CheckCheck, CircleDot, Clock, EllipsisVertical, Hash, Heart, House, Inbox, ListChecks, LoaderCircle, Pencil, Pin, RefreshCw, RotateCw, Star, Trash2, Undo2 } from '@lucide/svelte';
  import { api } from '../lib/api';
  import DocRow from './DocRow.svelte';

  let searchInput = $state<HTMLInputElement>();
  let refreshing = $state(false);
  /** Changes that wait have to go first, which can take some seconds. */
  let emptying = $state(false);
  let searchTimer: ReturnType<typeof setTimeout>;

  const v = $derived(app.view);
  const saved = $derived(v.kind === 'view' ? app.views.find((x) => x.id === v.id) : undefined);
  /** Only the text: each sync brings new objects, and they must not replace what the user types. */
  const savedQuery = $derived(saved?.query ?? '');
  let draftQuery = $state('');
  let nameInput = $state<HTMLInputElement>();
  /** The document whose actions are open. Without a mouse, a button in its row opens them. */
  let actionsOf = $state('');
  let rowsEl = $state<HTMLElement>();
  /** Loads the next page when about 40 rows are left: a key that is held down needs some time ahead. The focus of the keyboard scrolls the list too. */
  function loadNearEnd() {
    if (rowsEl && rowsEl.scrollHeight - rowsEl.scrollTop - rowsEl.clientHeight < 3000) app.loadMore();
  }
  // Another list starts at the top, also when its first document is the same. The first run is the return from the reader.
  let shown = app.listNumber;
  $effect(() => {
    if (app.listNumber === shown) return;
    shown = app.listNumber;
    if (rowsEl) rowsEl.scrollTop = 0;
  });
  // The page that came can be too short to scroll, and a load of the whole list can have stopped that of a page.
  $effect(() => {
    void app.docs.length;
    if (app.more && !app.loading && !app.loadingMore) loadNearEnd();
  });

  /** The strip of the last visible row opens below the edge of the list. */
  function showOpen(node: HTMLElement, open: boolean) {
    if (open) node.scrollIntoView({ block: 'nearest' });
  }

  // Another device can change the query while the user types here. Then their text stays.
  let shownQuery = '';
  let shownView = '';
  $effect(() => {
    const [id, query] = [saved?.id ?? '', savedQuery];
    if (id !== shownView || untrack(() => draftQuery) === shownQuery) draftQuery = query;
    [shownView, shownQuery] = [id, query];
  });
  $effect(() => {
    void v;
    actionsOf = '';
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

  /** Changes the view with the value of a field. The field goes back if that did not work. */
  async function edit(field: HTMLInputElement | HTMLSelectElement, name: 'icon' | 'name' | 'sort' | 'split') {
    if (!saved) return;
    const old = saved[name] ?? '';
    if (!(await app.updateView(saved.id, { [name]: field.value }))) field.value = old;
  }

  const canSaveSearch = $derived(v.kind === 'search' && !!v.q.trim() && isFilterQuery(v.q) && !app.listError);

  async function saveSearchAsView() {
    if (v.kind !== 'search') return;
    if (await app.createView('New view', v.q.trim())) setTimeout(() => nameInput?.select(), 50);
  }

  async function deleteView() {
    if (saved && connection.mayChange() && confirm(`Delete the view "${saved.name}"? Its documents stay in your library.`)) app.removeView(saved.id);
  }

  const eyebrow = $derived(v.kind === 'library' ? 'Library' : v.kind === 'feed' ? (v.folder ? 'Feed folder' : 'Feed') : v.kind === 'tag' ? 'Tag' : v.kind === 'view' ? 'Filtered view' : v.kind === 'topic' ? 'Topic' : v.kind === 'problem' ? 'Needs a look' : '');
  /** What the topic is about. Loaded once: the list can open from a chip, before the Topics screen. */
  const about = $derived(v.kind === 'topic' ? app.topics?.find((t) => t.name === v.topic)?.description : v.kind !== 'problem' ? '' : v.problem === NO_TOPIC ? 'These documents have no topic.' : 'What a job found here can be wrong.');
  $effect(() => {
    if (v.kind === 'topic' && !untrack(() => app.topics)) app.loadTopics();
  });
  const categories = [
    { id: '', label: 'All' },
    { id: 'article', label: 'Articles' },
    { id: 'pdf', label: 'PDFs' },
    { id: 'rss', label: 'RSS' },
  ];
  const moveIcons = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };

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
    try {
      await api.markFeedSeen(v.kind === 'feed' ? { feed_id: v.feedId, folder: v.folder } : {});
    } catch (e) {
      return app.error(e);
    }
    app.toast('Marked all as seen');
    app.loadDocs();
    app.refreshMeta();
  }

  async function emptyTrash() {
    if (emptying || !connection.mayChange() || !confirm('Delete all documents in the Trash? You cannot undo this.')) return;
    emptying = true;
    try {
      await api.emptyTrash();
    } catch (e) {
      return app.error(e);
    } finally {
      emptying = false;
    }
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
    // Enter presses these buttons. It does not open the document that has the focus in the list.
    if (e.key === 'Enter' && (e.target as HTMLElement).closest('.more, .menu, .bulk, .end')) return;
    const action = app.actionFor(e, 'lists');
    if (!action) return;
    e.preventDefault();
    const doc = app.focused;
    switch (action) {
      case 'lists.next':
        app.focusIndex = Math.min(app.focusIndex + 1, app.docs.length - 1);
        break;
      case 'lists.previous':
        app.focusIndex = Math.max(app.focusIndex - 1, 0);
        break;
      case 'lists.open':
        if (doc) app.open(doc);
        break;
      case 'lists.archive':
        move('archive');
        break;
      case 'lists.later':
        move('later');
        break;
      case 'lists.shortlist':
        move('shortlist');
        break;
      case 'lists.inbox':
        move('inbox');
        break;
      case 'lists.favorite':
        if (doc) app.toggleFavorite(doc);
        break;
      case 'lists.bump':
        if (doc) app.bump(doc);
        break;
      case 'lists.bulk':
        app.openBulk();
        break;
      case 'lists.seen':
        if (doc) app.toggleSeen(doc);
        break;
      case 'lists.metadata':
        app.editMetadata(doc);
        break;
      case 'lists.retry':
        if (doc?.status === 'failed') app.retry(doc);
        break;
      case 'lists.delete':
        if (doc) app.trash(doc);
        break;
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="list card">
  <header class={[canSaveSearch && 'full']}>
    <div class={['heading', !saved && 'screen-title']}>
      {#if eyebrow}<div class="eyebrow screen-title">{eyebrow}</div>{/if}
      {#if saved}
        <div class="vname">
          <input class="emoji" value={saved.icon ?? ''} placeholder="🔎" maxlength="4" title="Icon" onchange={(e) => edit(e.currentTarget, 'icon')} />
          <input bind:this={nameInput} class="name" value={saved.name} title="Name" onchange={(e) => edit(e.currentTarget, 'name')} />
        </div>
      {:else}
        <h1>{app.title}</h1>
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
    {#if canSaveSearch}
      <button class="btn" onclick={saveSearchAsView}><BookmarkPlus size={14} /> Save as view</button>
    {/if}
    <span class="spacer"></span>
    {#if saved}
      <button class={['icon-btn', saved.pinned && 'active']} title="Show in the sidebar" onclick={() => app.updateView(saved.id, { pinned: !saved.pinned })}><Pin size={15} /></button>
      <button class={['icon-btn', saved.on_home && 'active']} title="Show on Home" onclick={() => app.showOnHome(saved, !saved.on_home)}><House size={15} /></button>
      <button class={['icon-btn', saved.show_count && 'active']} title="Show a count in the sidebar" onclick={() => app.updateView(saved.id, { show_count: !saved.show_count })}><Hash size={15} /></button>
      <button class="icon-btn" title="Delete this view" onclick={deleteView}><Trash2 size={15} /></button>
    {/if}
    {#if v.kind === 'library' || v.kind === 'tag' || v.kind === 'search' || v.kind === 'topic' || v.kind === 'problem'}
      <div class="seg scroll-x">
        {#each categories as c}
          <button
            class={{ on: app.category === c.id }}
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
      <button class="btn danger" onclick={emptyTrash} disabled={emptying}><Trash2 size={14} /> {emptying ? 'Emptying…' : 'Empty Trash'}</button>
    {/if}
    {#if app.canBulk}
      <button class="icon-btn bulk" title={app.withKey('Bulk actions', 'lists.bulk')} aria-label="Bulk actions" onclick={() => app.openBulk()}><ListChecks size={16} /></button>
    {/if}
    <span class="n" title={app.more ? 'There are more. They load when you scroll down.' : undefined}>{app.docs.length}{app.more ? '+' : ''}</span>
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
      <select class="input" value={saved.sort} title="Sort" onchange={(e) => edit(e.currentTarget, 'sort')}>
        {#each sorts as [id, label]}<option value={id}>{label}</option>{/each}
      </select>
      <select class="input" value={saved.split} title="Split into tabs" onchange={(e) => edit(e.currentTarget, 'split')}>
        <option value="none">No tabs</option>
        <option value="location">Tabs by location</option>
        <option value="seen">Tabs by seen state</option>
      </select>
    </div>
    {#if splitTabs.length}
      <div class="tabs scroll-x">
        {#each splitTabs as [id, label]}
          <button
            class={{ on: app.splitTab === id }}
            onclick={() => {
              app.splitTab = id;
              app.loadDocs();
            }}>{label}</button
          >
        {/each}
      </div>
    {/if}
  {/if}

  {#if v.kind === 'search' && connection.away && !isFilterQuery(v.q)}
    <p class="hint" role="status">The server does not answer, so this searches the copy on this device. It looks in titles, authors, sites, summaries, notes and tags, not in the full text.</p>
  {/if}

  {#if about}<p class="hint about" dir="auto">{about}</p>{/if}

  <div class="rows" bind:this={rowsEl} onscroll={loadNearEnd}>
    {#each app.docs as doc, i (doc.id)}
      <div class="wrap">
        <DocRow {doc} focused={i === app.focusIndex} onopen={() => app.open(doc)} onfocus={() => (app.focusIndex = i)} />
        <button
          class="icon-btn more"
          aria-label={`Actions for ${doc.title}`}
          aria-expanded={actionsOf === doc.id}
          onclick={() => {
            actionsOf = actionsOf === doc.id ? '' : doc.id;
            app.focusIndex = i;
          }}><EllipsisVertical size={18} /></button
        >
        {#if i === app.focusIndex || actionsOf === doc.id}
          <div class={['actions', actionsOf === doc.id && 'open']} {@attach (node) => showOpen(node, actionsOf === doc.id)}>
            {#if doc.status === 'failed' && !doc.deleted_at}
              <button class="icon-btn" title={app.withKey('Retry', 'lists.retry')} onclick={() => app.retry(doc)}><RotateCw size={15} /><span>Retry</span></button>
            {/if}
            {#if doc.deleted_at}
              <button class="icon-btn" title="Restore" onclick={() => app.restore(doc)}><Undo2 size={15} /><span>Restore</span></button>
            {:else}
              {#each app.locations.filter((l) => l !== doc.location) as loc}
                {const Icon = $derived(moveIcons[loc])}
                <button class="icon-btn" title={app.moveTitle(loc, 'lists')} onclick={() => app.move(doc, loc)}><Icon size={15} /><span>{LOCATION_LABEL[loc]}</span></button>
              {/each}
              {#if actionsOf === doc.id}
                <button class={['icon-btn', doc.tags.includes('favorite') && 'active']} aria-pressed={doc.tags.includes('favorite')} onclick={() => app.toggleFavorite(doc)}><Heart size={15} /><span>Favorite</span></button>
              {/if}
            {/if}
            {#if actionsOf === doc.id && !doc.deleted_at}
              <button
                class="icon-btn"
                onclick={() => {
                  actionsOf = '';
                  app.bump(doc);
                }}><ArrowUpToLine size={15} /><span>Bump to top</span></button
              >
              <button class="icon-btn" onclick={() => app.toggleSeen(doc)}><CircleDot size={15} /><span>Toggle seen</span></button>
              {#if app.canEditMetadata(doc)}
                <button class="icon-btn" onclick={() => app.editMetadata(doc)}><Pencil size={15} /><span>Edit metadata</span></button>
              {/if}
            {/if}
            <button class="icon-btn" title={app.withKey('Delete', 'lists.delete')} onclick={() => app.trash(doc)}><Trash2 size={15} /><span>Delete</span></button>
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
      {:else if app.needsServer}
        <div class="empty" role="status">
          <strong>This view needs a connection</strong>
          <span>Its query has a field that only the server can answer.</span>
        </div>
      {:else if app.loadError}
        <div class="empty" role="status">
          <strong>Margin could not load this list</strong>
          <span>{app.loadError}</span>
          <button class="btn" onclick={() => app.loadDocs()}>Try again</button>
        </div>
      {:else if v.kind === 'view' && !saved}
        <!-- Nothing while the views load. -->
        {#if app.viewsError}
          <div class="empty" role="status">
            <strong>Margin could not load this view</strong>
            <span>{app.viewsError}</span>
            <button class="btn" onclick={() => app.refreshMeta()}>Try again</button>
          </div>
        {:else if app.viewsLocal}
          <div class="empty" role="status">
            <strong>This view is not on this device yet</strong>
            <span>It shows when Margin has it from the server.</span>
          </div>
        {/if}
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
          {:else if v.kind === 'topic'}
            <strong>No documents have this topic</strong>
            <button class="btn" onclick={() => app.navigate({ kind: 'topics' })}>All topics</button>
          {:else if v.kind === 'problem'}
            <strong>No documents need a look here</strong>
            <button class="btn" onclick={() => app.navigate({ kind: 'topics' })}>All topics</button>
          {:else if v.kind === 'trash'}
            <strong>The Trash is empty</strong>
          {:else}
            <strong>Nothing here</strong>
            <span>{#if app.keyOf('everywhere.add')}Press <kbd>{app.keyOf('everywhere.add')}</kbd> to add a link{:else}Add a link{/if}, or drop a PDF on the window.</span>
          {/if}
        </div>
      {/if}
    {/each}
    {#if app.loadingMore}
      <div class="end" role="status"><LoaderCircle size={14} class="spin" /> Loading more</div>
    {:else if app.moreError}
      <div class="end" role="status">
        <span>Margin could not load more documents. {app.moreError}</span>
        <button class="btn" onclick={() => app.loadMore(true)}>Try again</button>
      </div>
    {/if}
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
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .heading {
    min-width: 0;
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
    background: var(--field-soft);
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
    background: var(--well-strong);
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
  .hint {
    margin: 0;
    padding: 8px 18px;
    border-bottom: 1px solid var(--border);
    color: var(--muted);
    font-size: 12.5px;
  }
  .about {
    overflow-wrap: anywhere;
  }
  .rows {
    flex: 1;
    overflow-y: auto;
    padding: 8px;
  }
  .wrap {
    position: relative;
  }
  .end {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 8px 12px;
    padding: 14px;
    color: var(--muted);
    text-align: center;
  }
  .end :global(.spin) {
    color: var(--accent);
    animation: spin 1.1s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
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
    background: var(--raised);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-row);
  }
  .more,
  .actions span {
    display: none;
  }
  /* Without a mouse no row has the focus before a tap, and a tap opens the document. So each row has a button for its actions. */
  @media (max-width: 760px), (hover: none) {
    .more {
      display: grid;
      position: absolute;
      top: 8px;
      right: 4px;
    }
    .actions {
      display: none;
    }
    .actions.open {
      display: flex;
      position: static;
      transform: none;
      flex-wrap: wrap;
      justify-content: flex-end;
      margin: 2px 0 8px;
      box-shadow: none;
    }
    /* Without a mouse there is no tooltip, so each icon has its word. */
    .actions.open .icon-btn {
      display: flex;
      align-items: center;
      gap: 7px;
      width: auto;
      padding: 0 10px;
      font-weight: 600;
    }
    .actions.open span {
      display: inline;
    }
  }
  /* The button to save the search leaves no room for the field. */
  @media (max-width: 1050px) {
    header.full {
      flex-wrap: wrap;
    }
  }
  @media (max-width: 760px) {
    header {
      flex-wrap: wrap;
      padding: 8px 12px;
    }
    .heading,
    .search {
      flex: 1 1 100%;
      max-width: none;
      margin: 0;
    }
    .spacer {
      display: none;
    }
    .n {
      margin-left: auto;
    }
    .vname {
      margin: 0 0 0 -6px;
    }
    .vname input {
      height: 40px;
    }
    .vname .name {
      flex: 1;
      min-width: 0;
    }
    .vbar {
      flex-wrap: wrap;
      padding: 8px 12px;
    }
    .vbar .query {
      flex: 1 1 100%;
    }
    .vbar select {
      flex: 1;
      min-width: 0;
    }
    .tabs {
      padding: 0 8px;
    }
    .tabs button {
      margin-bottom: 0;
    }
    .rows {
      padding: 6px;
    }
  }
  /* Room for a count like 1000+ beside the categories. */
  @media (max-width: 359px) {
    .seg button {
      padding: 0 7px;
    }
  }
</style>
