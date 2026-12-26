<script lang="ts">
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import type { Location, View } from '../lib/types';
  import {
    Archive, BookOpenText, Clock, Highlighter, House, Inbox, Plus, Rss, Search, Settings, Star, Tag, Trash2, Upload, Radio,
  } from '@lucide/svelte';

  let { onupload }: { onupload: () => void } = $props();

  const icons: Record<Location, typeof Inbox> = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Rss };

  function is(v: View): boolean {
    if (app.openDocId) return false;
    return JSON.stringify(app.view) === JSON.stringify(v);
  }
</script>

{#snippet item(view: View, label: string, Icon: typeof Inbox, count?: number, accent = false)}
  <button class="item" class:active={is(view)} onclick={() => app.navigate(view)}>
    <Icon size={15} />
    <span class="label">{label}</span>
    {#if count}<span class="count" class:accent>{count}</span>{/if}
  </button>
{/snippet}

<aside class="card">
  <div class="brand" data-tauri-drag-region>
    <BookOpenText size={19} />
    <span data-tauri-drag-region>Margin</span>
  </div>

  <button class="search" onclick={() => (app.paletteOpen = true)}>
    <Search size={14} />
    <span>Search</span>
    <kbd>⌘K</kbd>
  </button>

  <div class="quick">
    <button class="btn primary" onclick={() => (app.addOpen = true)} title="Add a link (A)"><Plus size={14} /> Add link</button>
    <button class="icon-btn" onclick={onupload} title="Upload a PDF (U)"><Upload size={15} /></button>
  </div>

  <nav>
    {@render item({ kind: 'home' }, 'Home', House)}

    <div class="eyebrow">Library</div>
    {#each app.locations as loc}
      {@render item({ kind: 'library', location: loc }, LOCATION_LABEL[loc], icons[loc], app.counts[loc])}
    {/each}

    <div class="eyebrow">
      Views
      <button class="mini" title="All views" onclick={() => app.navigate({ kind: 'views' })}><Plus size={13} /></button>
    </div>
    {#each app.views.filter((v) => v.pinned) as view (view.id)}
      <button class="item" class:active={is({ kind: 'view', id: view.id })} onclick={() => app.navigate({ kind: 'view', id: view.id })}>
        <span class="emoji">{view.icon || '🔎'}</span>
        <span class="label">{view.name}</span>
        {#if view.count}<span class="count">{view.count}</span>{/if}
      </button>
    {/each}

    <div class="eyebrow">
      Feed
      <button class="mini" title="Manage feeds" onclick={() => app.navigate({ kind: 'feeds' })}><Plus size={13} /></button>
    </div>
    {@render item({ kind: 'feed', unseenOnly: true }, 'Unseen', Radio, app.counts.feed_unseen, true)}
    {@render item({ kind: 'feed', unseenOnly: false }, 'All items', Rss)}
    {#each app.feeds as feed (feed.id)}
      <button
        class="item sub"
        class:active={is({ kind: 'feed', feedId: feed.id, unseenOnly: false })}
        onclick={() => app.navigate({ kind: 'feed', feedId: feed.id, unseenOnly: false })}
      >
        <span class="dot" class:on={feed.unseen > 0}></span>
        <span class="label">{feed.title}</span>
        {#if feed.unseen}<span class="count">{feed.unseen}</span>{/if}
      </button>
    {/each}

    {#if app.tags.length}
      <div class="eyebrow">Tags</div>
      {#each app.tags as tag (tag.name)}
        {@render item({ kind: 'tag', tag: tag.name }, tag.name, tag.name === 'favorite' ? Star : Tag, tag.count)}
      {/each}
    {/if}
  </nav>

  <div class="foot">
    <button class="icon-btn" class:active={is({ kind: 'highlights' })} title="Highlights" onclick={() => app.navigate({ kind: 'highlights' })}>
      <Highlighter size={15} />
    </button>
    <button class="icon-btn" class:active={is({ kind: 'trash' })} title="Trash" onclick={() => app.navigate({ kind: 'trash' })}>
      <Trash2 size={15} />
    </button>
    <button class="icon-btn" class:active={app.view.kind === 'settings' && !app.openDocId} title="Settings" onclick={() => app.navigate({ kind: 'settings' })}>
      <Settings size={15} />
    </button>
    <span class="spacer"></span>
    <button class="who" title={`Signed in as ${app.user?.name} (${app.user?.email})`} aria-label="Your account" onclick={() => app.navigate({ kind: 'settings', tab: 'account' })}>
      {Array.from(app.user?.name ?? '')[0]?.toUpperCase()}
    </button>
    <button class="icon-btn" title="Keyboard shortcuts (?)" onclick={() => (app.helpOpen = true)}>?</button>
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
    background: rgba(4, 9, 16, 0.5);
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
    margin: 0 -4px;
    padding: 0 4px;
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
    color: #c3cfdd;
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
    color: #fff;
  }
  .item.active :global(svg) {
    color: var(--accent);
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
</style>
