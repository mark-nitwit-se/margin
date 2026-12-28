<script lang="ts">
  import { RowDrag } from '../lib/drag.svelte';
  import { LOCATION_ICON } from '../lib/icons';
  import { phone } from '../lib/layout.svelte';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import type { Feed, FeedFolder, View } from '../lib/types';
  import StatusLine from './StatusLine.svelte';
  import {
    BookOpenText, ChevronRight, GalleryHorizontalEnd, Highlighter, House, Inbox, Plus, Rss, Search, Settings, Shapes, Star, Tag, Trash2, Upload, Radio, X,
  } from '@lucide/svelte';

  let { onupload, onclose }: { onupload: () => void; /** Closes the menu of the phone layout. */ onclose: () => void } = $props();
  let closeButton = $state<HTMLElement>();

  // After the click that opened the menu: `App.svelte` takes the focus from a button then.
  $effect(() => {
    if (phone.current && app.menuOpen) setTimeout(() => closeButton?.focus());
  });

  /** Runs an action that is not a screen, and closes the menu. */
  function leave(action: () => void) {
    app.menuOpen = false;
    action();
  }

  /** The Feed is a place to follow here, and in the other lists one to move to. */
  const icons = { ...LOCATION_ICON, feed: Rss };

  function is(v: View): boolean {
    if (app.openDocId) return false;
    return JSON.stringify(app.view) === JSON.stringify(v);
  }

  const pinned = $derived(app.views.filter((v) => v.pinned));
  const drag = new RowDrag((id, { id: other, after }) => app.moveView(id, other, after));
  $effect(() => () => drag.stop());

  /** The class of the line that shows where the dragged view lands. */
  const line = (id: string) => drag.landing?.id === id && (drag.landing.after ? 'line-after' : 'line-before');

  const isFeed = (feed: Feed) => is({ kind: 'feed', feedId: feed.id, unseenOnly: false });
</script>

{#snippet item(view: View, label: string, Icon: typeof Inbox, count?: number, accent = false)}
  <button class={['item', is(view) && 'active']} onclick={() => app.navigate(view)}>
    <Icon size={15} />
    <span class="label">{label}</span>
    {#if count}<span class={['count', accent && 'accent']}>{count}</span>{/if}
  </button>
{/snippet}

{#snippet feedRow(feed: Feed, inFolder: boolean)}
  <button
    class={['item sub', inFolder && 'nested', isFeed(feed) && 'active']}
    onclick={() => app.navigate({ kind: 'feed', feedId: feed.id, unseenOnly: false })}
  >
    <span class={['dot', feed.unseen > 0 && 'on']}></span>
    <span class="label">{feed.title}</span>
    {#if feed.unseen}<span class="count">{feed.unseen}</span>{/if}
  </button>
{/snippet}

{#snippet folderRow(folder: FeedFolder, open: boolean)}
  <!-- A closed folder also stands for the feed in it that is on the screen. -->
  <div class={['item folder', (is({ kind: 'feed', folder: folder.name, unseenOnly: false }) || (!open && folder.feeds.some(isFeed))) && 'active']}>
    <button
      class={['toggle', open && 'open']}
      title={`Folder ${folder.name}`}
      aria-label={`Folder ${folder.name}`}
      aria-expanded={open}
      onclick={() => app.toggleFolder(folder.name)}><ChevronRight size={14} /></button
    >
    <button class="open-folder" onclick={() => app.navigate({ kind: 'feed', folder: folder.name, unseenOnly: false })}>
      <span class="label">{folder.name}</span>
      {#if folder.unseen}<span class="count">{folder.unseen}</span>{/if}
    </button>
  </div>
  {#if open}
    {#each folder.feeds as feed (feed.id)}
      {@render feedRow(feed, true)}
    {/each}
  {/if}
{/snippet}

<aside class={['card', app.menuOpen && 'open']} role={phone.current ? 'dialog' : undefined} aria-modal={phone.current || undefined} aria-label={phone.current ? 'Menu' : undefined} inert={phone.current && !app.menuOpen}>
  <div class="brand" data-tauri-drag-region>
    <BookOpenText size={19} />
    <span data-tauri-drag-region>Margin</span>
    {#if phone.current}<button bind:this={closeButton} class="icon-btn close" aria-label="Close the menu" onclick={onclose}><X size={18} /></button>{/if}
  </div>

  <button class="search" onclick={() => leave(() => (app.paletteOpen = true))}>
    <Search size={14} />
    <span>Search</span>
    <kbd>⌘K</kbd>
  </button>

  <div class="quick">
    <button class="btn primary" onclick={() => leave(() => (app.addOpen = true))} title={app.withKey('Add a link', 'everywhere.add')}><Plus size={14} /> Add link</button>
    <button class="icon-btn" onclick={() => leave(onupload)} title={app.withKey('Upload a PDF', 'everywhere.upload')}><Upload size={15} /></button>
  </div>

  <nav>
    {@render item({ kind: 'home' }, 'Home', House)}
    {#if app.settings.dailyReview}{@render item({ kind: 'review' }, 'Daily review', GalleryHorizontalEnd)}{/if}

    <div class="eyebrow">Library</div>
    {#each app.locations as loc}
      {@render item({ kind: 'library', location: loc }, LOCATION_LABEL[loc], icons[loc], app.counts[loc])}
    {/each}
    <button class={['item', !app.openDocId && ['topics', 'topic', 'problem'].includes(app.view.kind) && 'active']} onclick={() => app.navigate({ kind: 'topics' })}>
      <Shapes size={15} />
      <span class="label">Topics</span>
    </button>

    <div class="eyebrow">
      Views
      <button class="mini" title="All views" onclick={() => app.navigate({ kind: 'views' })}><Plus size={13} /></button>
    </div>
    {#if pinned.length}
      <div class={['pinned', drag.id && 'dragging']}>
        {#each pinned as view (view.id)}
          <button
            class={['item', is({ kind: 'view', id: view.id }) && 'active', drag.id === view.id && 'dragged', line(view.id)]}
            data-id={view.id}
            onpointerdown={(e) => drag.start(e, view.id)}
            onclick={() => app.navigate({ kind: 'view', id: view.id })}
          >
            <span class="emoji">{view.icon || '🔎'}</span>
            <span class="label">{view.name}</span>
            {#if view.count}<span class="count">{view.count}</span>{/if}
          </button>
        {/each}
      </div>
    {/if}

    <div class="eyebrow">
      Feed
      <button class="mini" title="Manage feeds" onclick={() => app.navigate({ kind: 'feeds' })}><Plus size={13} /></button>
    </div>
    {@render item({ kind: 'feed', unseenOnly: true }, 'Unseen', Radio, app.counts.feed_unseen, true)}
    {@render item({ kind: 'feed', unseenOnly: false }, 'All items', Rss)}
    {#each app.folders as folder (folder.name)}
      {@render folderRow(folder, app.settings.openFolders.includes(folder.name))}
    {/each}
    {#each app.feedsWithoutFolder as feed (feed.id)}
      {@render feedRow(feed, false)}
    {/each}

    {#if app.tags.length}
      <div class="eyebrow">Tags</div>
      {#each app.tags as tag (tag.name)}
        {@render item({ kind: 'tag', tag: tag.name }, tag.name, tag.name === 'favorite' ? Star : Tag, tag.count)}
      {/each}
    {/if}
  </nav>

  <div class="status"><StatusLine /></div>

  <div class="foot">
    <button class={['icon-btn', !app.openDocId && app.view.kind === 'highlights' && 'active']} title="Highlights" onclick={() => app.navigate({ kind: 'highlights' })}>
      <Highlighter size={15} />
    </button>
    <button class={['icon-btn', is({ kind: 'trash' }) && 'active']} title="Trash" onclick={() => app.navigate({ kind: 'trash' })}>
      <Trash2 size={15} />
    </button>
    <button class={['icon-btn', app.view.kind === 'settings' && !app.openDocId && 'active']} title="Settings" onclick={() => app.navigate({ kind: 'settings' })}>
      <Settings size={15} />
    </button>
    <span class="spacer"></span>
    <button class="who" title={`Signed in as ${app.user?.name} (${app.user?.email})`} aria-label="Your account" onclick={() => app.navigate({ kind: 'settings', tab: 'account' })}>
      {Array.from(app.user?.name ?? '')[0]?.toUpperCase()}
    </button>
    <button class="icon-btn" title={app.withKey('Keyboard shortcuts', 'everywhere.help')} onclick={() => leave(() => (app.helpOpen = true))}>?</button>
  </div>
</aside>

<style>
  aside {
    display: flex;
    flex-direction: column;
    min-height: 0;
    padding: 12px 10px 8px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px 12px;
    font-size: 17px;
    font-weight: 780;
    letter-spacing: -0.02em;
  }
  :global(body.tauri) .brand {
    padding-top: 30px;
  }
  .brand :global(svg) {
    color: var(--accent);
  }
  .search {
    display: flex;
    align-items: center;
    gap: 8px;
    height: 32px;
    padding: 0 9px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
    background: var(--field-soft);
    color: var(--muted);
  }
  .search span {
    flex: 1;
    text-align: left;
  }
  .search:hover {
    border-color: var(--border-strong);
  }
  .quick {
    display: flex;
    gap: 6px;
    margin: 8px 0 6px;
  }
  .quick .btn {
    flex: 1;
    justify-content: center;
  }
  .quick .icon-btn {
    border: 1px solid var(--border-strong);
  }
  nav {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 1px;
    /* Room for the focus ring, which the edge would cut off. */
    margin: -4px -4px 0;
    padding: 4px 4px 0;
  }
  .eyebrow {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 8px 6px;
  }
  .mini {
    color: var(--accent);
    display: grid;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 29px;
    padding: 0 8px;
    border-radius: 7px;
    color: var(--nav);
    text-align: left;
    flex: none;
  }
  .item :global(svg) {
    color: var(--muted);
    flex: none;
  }
  .item:hover {
    background: var(--panel-hover);
  }
  .item.active {
    background: var(--accent-soft);
    color: var(--strong);
  }
  .item.active :global(svg) {
    color: var(--accent);
  }
  .pinned {
    display: flex;
    flex-direction: column;
    gap: 1px;
    flex: none;
  }
  .dragging,
  .dragging .item {
    cursor: grabbing;
  }
  .dragged {
    opacity: 0.45;
  }
  .line-before,
  .line-after {
    position: relative;
  }
  .line-before::before,
  .line-after::before {
    content: '';
    position: absolute;
    left: 4px;
    right: 4px;
    height: 2px;
    border-radius: 1px;
    background: var(--accent);
  }
  .line-before::before {
    top: -1.5px;
  }
  .line-after::before {
    bottom: -1.5px;
  }
  .emoji {
    width: 15px;
    font-size: 12.5px;
    text-align: center;
    flex: none;
  }
  .label {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    font-size: 11.5px;
    font-weight: 650;
    color: var(--accent);
    font-variant-numeric: tabular-nums;
  }
  .sub {
    padding-left: 12px;
    color: var(--muted);
  }
  .nested {
    padding-left: 30px;
  }
  .folder {
    padding: 0;
    gap: 0;
  }
  .toggle {
    display: grid;
    place-items: center;
    width: 31px;
    height: 100%;
    flex: none;
  }
  .toggle :global(svg) {
    transition: transform 0.12s;
  }
  .toggle.open :global(svg) {
    transform: rotate(90deg);
  }
  .open-folder {
    display: flex;
    align-items: center;
    gap: 9px;
    flex: 1;
    min-width: 0;
    height: 100%;
    padding-right: 8px;
    text-align: left;
  }
  .dot {
    width: 6px;
    height: 6px;
    margin: 0 4px;
    border-radius: 50%;
    background: var(--faint);
    opacity: 0.4;
    flex: none;
  }
  .dot.on {
    background: var(--accent);
    opacity: 1;
  }
  .status {
    padding: 0 8px;
  }
  .status:not(:empty) {
    padding-top: 8px;
  }
  .foot {
    display: flex;
    gap: 2px;
    padding-top: 8px;
    margin-top: 6px;
    border-top: 1px solid var(--border);
  }
  .spacer {
    flex: 1;
  }
  .who {
    align-self: center;
    width: 22px;
    height: 22px;
    margin: 0 4px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    font-size: 11px;
    font-weight: 700;
  }
  .who:hover {
    box-shadow: 0 0 0 1px var(--accent);
  }
  .close {
    margin-left: auto;
  }
  @media (max-width: 760px) {
    aside {
      position: fixed;
      top: 0;
      bottom: 0;
      left: 0;
      z-index: 41;
      width: min(300px, 84vw);
      padding: calc(8px + env(safe-area-inset-top, 0px)) 10px calc(8px + env(safe-area-inset-bottom, 0px)) calc(10px + env(safe-area-inset-left, 0px));
      border-width: 0 1px 0 0;
      border-radius: 0;
      background: var(--panel-solid);
      transform: translateX(-100%);
      visibility: hidden;
      transition: transform 0.18s ease-out, visibility 0s 0.18s;
    }
    aside.open {
      transform: none;
      visibility: visible;
      transition-delay: 0s;
    }
  }
  @media (max-width: 760px), (pointer: coarse) {
    .eyebrow {
      padding: 10px 0 0 8px;
      min-height: 40px;
    }
    .mini {
      place-items: center;
    }
    .item {
      min-height: 40px;
    }
    .toggle {
      width: 40px;
    }
  }
  @media (max-width: 760px), (hover: none) {
    .search kbd {
      display: none;
    }
  }
</style>
