<script lang="ts">
  import { api } from '../lib/api';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import type { Doc, Highlight } from '../lib/types';
  import { greeting, readingTime, relativeDate, timeLeft } from '../lib/util';
  import { BookOpen, ChevronLeft, ChevronRight, Clock, Coffee, Highlighter, Library, Play, Quote, Radio, RefreshCw, Sparkles } from '@lucide/svelte';
  import Cover from './Cover.svelte';

  let continuing = $state<Doc[]>([]);
  let recent = $state<Doc[]>([]);
  let feed = $state<Doc[]>([]);
  let quick = $state<Doc[]>([]);
  let long = $state<Doc[]>([]);
  let highlights = $state<Highlight[]>([]);
  let ci = $state(0);
  let hi = $state(0);
  let loaded = $state(false);
  /** The documents of each view that is on Home. */
  let viewDocs = $state<Record<string, Doc[]>>({});

  $effect(() => {
    app.revision;
    load();
  });

  async function load() {
    try {
      [continuing, recent, feed, quick, long, highlights] = await Promise.all([
        api.docs({ location: 'library', sort: 'continue', limit: 8 }),
        api.docs({ location: 'library', limit: 10 }),
        api.docs({ location: 'feed', seen: false, limit: 6 }),
        api.docs({ location: 'library', sort: 'short', limit: 5 }),
        api.docs({ location: 'library', sort: 'long', limit: 5 }),
        api.allHighlights(),
      ]);
      viewDocs = Object.fromEntries(
        await Promise.all(
          app.views
            .filter((view) => view.on_home)
            .map(async (view) => [view.id, await api.docs({ filter: view.query, sort: view.sort, limit: 4 }).catch(() => [])] as const),
        ),
      );
      ci = 0;
      hi = highlights.length ? Math.floor(Date.now() / 86400000) % highlights.length : 0;
      loaded = true;
    } catch (e) {
      app.error(e);
    }
  }

  const current = $derived(continuing[ci]);
  const quote = $derived(highlights[hi]);
  const total = $derived(app.locations.reduce((n, l) => n + (app.counts[l] ?? 0), 0));

  function openById(id: string) {
    app.openDocId = id;
  }
</script>

{#snippet mini(docs: Doc[], empty: string)}
  {#each docs as doc (doc.id)}
    <button class="mini" onclick={() => app.open(doc)}>
      <Cover {doc} />
      <span class="mt">
        <span class="t">{doc.title}</span>
        <span class="m">{doc.site_name ?? ''}{doc.word_count ? ` · ${readingTime(doc.word_count)}` : ''}</span>
      </span>
      <span class="when">{relativeDate(doc.saved_at)}</span>
    </button>
  {:else}
    <div class="none">{empty}</div>
  {/each}
{/snippet}

<div class="home">
  <header>
    <div class="mark"><Sparkles size={18} /></div>
    <div>
      <div class="eyebrow">Home</div>
      <h1>{greeting()}</h1>
    </div>
  </header>

  {#if loaded}
    <div class="grid">
      <section class="card continue">
        <div class="head">
          <BookOpen size={14} /> <b>Continue reading</b>
          <span class="spacer"></span>
          {#if continuing.length > 1}
            <button class="icon-btn sm" onclick={() => (ci = (ci - 1 + continuing.length) % continuing.length)}><ChevronLeft size={14} /></button>
            <span class="of">{ci + 1} of {continuing.length}</span>
            <button class="icon-btn sm" onclick={() => (ci = (ci + 1) % continuing.length)}><ChevronRight size={14} /></button>
          {/if}
        </div>
        {#if current}
          <div class="now">
            <Cover doc={current} size="hero" />
            <div class="info">
              <div class="title">{current.title}</div>
              <div class="sub">{current.author ?? current.site_name ?? ''}</div>
              <span class="spacer"></span>
              <div class="left"><b>{timeLeft(current)}</b> · {Math.round(current.reading_progress * 100)}% read</div>
              <div class="bar"><i style="width:{current.reading_progress * 100}%"></i></div>
              <button class="btn primary" onclick={() => app.open(current)}><Play size={13} /> Continue</button>
            </div>
          </div>
        {:else}
          <div class="none tall">Open a document and it will appear here.</div>
        {/if}
      </section>

      <section class="card quote">
        <div class="head">
          <Quote size={14} /> <b>Highlight of the day</b>
          <span class="spacer"></span>
          {#if highlights.length > 1}
            <button class="icon-btn sm" title="Another one" onclick={() => (hi = (hi + 1) % highlights.length)}><RefreshCw size={13} /></button>
          {/if}
        </div>
        {#if quote}
          <button class="q" onclick={() => openById(quote.doc_id)}>
            <blockquote>{quote.text.length > 260 ? quote.text.slice(0, 260) + '…' : quote.text}</blockquote>
            <cite>{quote.doc_title}</cite>
          </button>
        {:else}
          <div class="none tall">Select text in a document to make your first highlight.</div>
        {/if}
      </section>

      <section class="card stats">
        <div class="head"><Library size={14} /> <b>Your library</b></div>
        <div class="big">{total}<small>documents</small></div>
        <div class="tiles">
          {#each app.locations as loc}
            <button onclick={() => app.navigate({ kind: 'library', location: loc })}>
              <b>{app.counts[loc] ?? 0}</b><span>{LOCATION_LABEL[loc]}</span>
            </button>
          {/each}
          <button onclick={() => app.navigate({ kind: 'feed', unseenOnly: true })}>
            <b class="accent">{app.counts.feed_unseen ?? 0}</b><span>Unseen</span>
          </button>
          <button onclick={() => app.navigate({ kind: 'highlights' })}>
            <b>{highlights.length}</b><span>Highlights</span>
          </button>
        </div>
      </section>

      <section class="card wide">
        <div class="head">
          <Clock size={14} /> <b>Recently added</b><span class="spacer"></span>
          <button class="link" onclick={() => app.navigate({ kind: 'library', location: app.saveLocation })}>See all</button>
        </div>
        <div class="shelf">
          {#each recent as doc (doc.id)}
            <button class="tile" onclick={() => app.open(doc)}>
              <Cover {doc} size="card" />
              <span class="t">{doc.title}</span>
              <span class="m">{doc.site_name ?? ''}</span>
            </button>
          {:else}
            <div class="none tall">Press <kbd>A</kbd> to save your first link.</div>
          {/each}
        </div>
      </section>

      <section class="card">
        <div class="head">
          <Radio size={14} /> <b>New in Feed</b><span class="spacer"></span>
          <button class="link" onclick={() => app.navigate({ kind: 'feed', unseenOnly: true })}>See all</button>
        </div>
        {@render mini(feed.slice(0, 4), 'No unseen feed items.')}
      </section>

      <section class="card">
        <div class="head"><Coffee size={14} /> <b>Quick reads</b></div>
        {@render mini(quick.slice(0, 4), 'No short documents.')}
      </section>

      <section class="card">
        <div class="head"><BookOpen size={14} /> <b>Long reads</b></div>
        {@render mini(long.slice(0, 4), 'No long documents.')}
      </section>

      {#each app.views.filter((v) => v.on_home && viewDocs[v.id]) as view (view.id)}
        <section class="card">
          <div class="head">
            <span>{view.icon || '🔎'}</span> <b>{view.name}</b><span class="spacer"></span>
            <button class="link" onclick={() => app.navigate({ kind: 'view', id: view.id })}>See all</button>
          </div>
          {@render mini(viewDocs[view.id], 'No documents match this view.')}
        </section>
      {/each}

      <section class="card">
        <div class="head">
          <Highlighter size={14} /> <b>Recently highlighted</b><span class="spacer"></span>
          <button class="link" onclick={() => app.navigate({ kind: 'highlights' })}>See all</button>
        </div>
        {#each highlights.slice(0, 3) as h (h.id)}
          <button class="hl" onclick={() => openById(h.doc_id)}>
            <span class="ht">{h.text}</span>
            <span class="m">{h.doc_title}</span>
          </button>
        {:else}
          <div class="none">No highlights.</div>
        {/each}
      </section>
    </div>
  {/if}
</div>

<style>
  .home {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 6px 4px 20px 2px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 4px 4px 14px;
  }
  .mark {
    width: 38px;
    height: 38px;
    display: grid;
    place-items: center;
    border-radius: 10px;
    color: var(--accent);
    background: var(--accent-soft);
    border: 1px solid rgba(43, 184, 242, 0.3);
  }
  h1 {
    margin: 1px 0 0;
    font-size: 21px;
    font-weight: 740;
    letter-spacing: -0.02em;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }
  section {
    padding: 14px;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .wide {
    grid-column: span 2;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 7px;
    margin-bottom: 8px;
    min-height: 22px;
  }
  .head :global(svg) {
    color: var(--accent);
  }
  .head b {
    font-weight: 660;
  }
  .spacer {
    flex: 1;
  }
  .of {
    color: var(--faint);
    font-size: 11.5px;
  }
  .icon-btn.sm {
    width: 22px;
    height: 22px;
  }
  .link {
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
  }
  .link:hover {
    color: var(--accent);
  }
  .now {
    display: flex;
    gap: 14px;
    flex: 1;
  }
  .info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
    align-items: flex-start;
  }
  .title {
    font-size: 16px;
    font-weight: 700;
    letter-spacing: -0.01em;
    line-height: 1.25;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .sub,
  .left {
    color: var(--muted);
    font-size: 12px;
  }
  .left b {
    color: var(--text);
  }
  .bar {
    align-self: stretch;
    height: 4px;
    border-radius: 4px;
    background: rgba(125, 170, 215, 0.16);
    margin-bottom: 6px;
  }
  .bar i {
    display: block;
    height: 100%;
    border-radius: 4px;
    background: var(--accent);
  }
  .q {
    flex: 1;
    text-align: left;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  blockquote {
    margin: 0;
    font-family: var(--serif);
    font-size: 18px;
    line-height: 1.42;
    color: #f1f5fa;
  }
  cite {
    font-style: normal;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .big {
    font-size: 40px;
    font-weight: 760;
    letter-spacing: -0.03em;
    line-height: 1;
  }
  .big small {
    font-size: 12px;
    font-weight: 500;
    letter-spacing: 0;
    color: var(--muted);
    margin-left: 8px;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(78px, 1fr));
    gap: 6px;
    margin-top: 12px;
  }
  .tiles button {
    display: grid;
    gap: 1px;
    padding: 8px 10px;
    text-align: left;
    border-radius: 9px;
    border: 1px solid var(--border);
    background: rgba(4, 9, 16, 0.35);
  }
  .tiles button:hover {
    border-color: var(--border-strong);
  }
  .tiles b {
    font-size: 16px;
    font-variant-numeric: tabular-nums;
  }
  .tiles .accent {
    color: var(--accent);
  }
  .tiles span {
    font-size: 11px;
    color: var(--muted);
  }
  .shelf {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: 148px;
    gap: 12px;
    overflow-x: auto;
    padding-bottom: 4px;
  }
  .tile {
    display: grid;
    gap: 5px;
    text-align: left;
    align-content: start;
  }
  .tile:hover :global(.cover) {
    border-color: var(--accent);
  }
  .t {
    overflow-wrap: anywhere;
    font-weight: 600;
    line-height: 1.3;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .m {
    font-size: 11.5px;
    color: var(--faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mini {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px;
    margin: 0 -6px;
    border-radius: 9px;
    text-align: left;
  }
  .mini:hover,
  .hl:hover {
    background: var(--panel-hover);
  }
  .mini :global(.cover) {
    width: 52px;
    height: 38px;
  }
  .mt {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 1px;
  }
  .mini .t {
    -webkit-line-clamp: 1;
    line-clamp: 1;
  }
  .when {
    font-size: 11px;
    color: var(--faint);
  }
  .hl {
    display: grid;
    gap: 3px;
    text-align: left;
    padding: 7px 6px 7px 10px;
    margin: 0 -6px;
    border-radius: 9px;
    border-left: 2px solid #e9c46a;
    border-top-left-radius: 0;
    border-bottom-left-radius: 0;
  }
  .ht {
    font-family: var(--serif);
    font-size: 14px;
    line-height: 1.4;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .none {
    color: var(--faint);
    padding: 8px 0;
  }
  .none.tall {
    flex: 1;
    display: grid;
    place-items: center;
    text-align: center;
    padding: 24px;
  }
  @media (max-width: 1050px) {
    .grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
</style>
