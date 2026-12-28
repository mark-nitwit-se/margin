<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import type { HomeSection } from '../lib/home';
  import type { DigestItem, Doc, Highlight } from '../lib/types';
  import { dayInWords, focusAfterKey, greeting, readingTime, relativeDate, timeLeft } from '../lib/util';
  import { ArrowDown, ArrowUp, BookOpen, CalendarDays, Check, ChevronLeft, ChevronRight, Clock, EyeOff, GalleryHorizontalEnd, Highlighter, Library, Play, Quote, Radio, RefreshCw, Sparkles } from '@lucide/svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import Cover from './Cover.svelte';
  import HighlightImage from './HighlightImage.svelte';

  let continuing = $state<Doc[]>([]);
  let recent = $state<Doc[]>([]);
  let feed = $state<Doc[]>([]);
  let highlights = $state<Highlight[]>([]);
  /** The name of an image is no quote. */
  const quotes = $derived(highlights.filter((h) => !h.image));
  let ci = $state(0);
  let hi = $state(0);
  let loaded = $state(false);
  /** The documents of each view that is on Home, or why there are none. */
  let viewDocs = $state.raw<Record<string, { docs: Doc[]; error?: string }>>({});
  let viewDocsSeq = 0;
  let resetting = $state(false);
  let root: HTMLElement;

  /** What the cards of the views need from them. As text, so that a new list with the same views loads nothing. */
  const viewQueries = $derived(JSON.stringify(app.views.filter((v) => v.on_home).map((v) => [v.id, v.query, v.sort])));
  const digest = $derived(app.digest);
  const digestShown = $derived(app.home.shown.some((s) => s.key === 'digest'));
  const review = $derived(app.review);
  const reviewShown = $derived(app.home.shown.some((s) => s.key === 'review'));
  /** What is left of the daily review. */
  const toReview = $derived(review && 'items' in review ? review.items.filter((h) => !h.done) : []);
  const editing = $derived(loaded && app.viewsLoaded && app.editingHome);

  $effect(() => {
    app.revision;
    load();
  });

  $effect(() => {
    app.revision;
    loadViewDocs(JSON.parse(viewQueries));
  });

  $effect(() => {
    app.revision;
    if (digestShown) app.loadDigest();
  });

  $effect(() => {
    app.revision;
    if (reviewShown) app.loadReview();
  });

  $effect(() => () => {
    app.editingHome = false;
  });

  async function load() {
    // A new load, after a change on another device, leaves the user where they are.
    const [atDoc, atQuote] = untrack(() => [continuing[ci]?.id, quotes[hi]?.id]);
    try {
      [continuing, recent, feed, highlights] = await Promise.all([
        api.docs({ location: 'library', sort: 'continue', limit: 8 }),
        api.docs({ location: 'library', limit: 10 }),
        api.docs({ location: 'feed', seen: false, limit: 6 }),
        api.allHighlights(),
      ]);
      const [doc, quote] = [continuing.findIndex((d) => d.id === atDoc), quotes.findIndex((h) => h.id === atQuote)];
      ci = doc >= 0 ? doc : Math.min(ci, Math.max(0, continuing.length - 1));
      if (quote >= 0) hi = quote;
      else if (!loaded || hi >= quotes.length) hi = quotes.length ? Math.floor(Date.now() / 86400000) % quotes.length : 0;
      loaded = true;
    } catch (e) {
      app.error(e);
    }
  }

  async function loadViewDocs(views: [id: string, query: string, sort: string][]) {
    const seq = ++viewDocsSeq;
    const results = await Promise.all(
      views.map(async ([id, filter, sort]) => {
        const result = await api.docs({ filter, sort, limit: 4 }).then((docs) => ({ docs }), (e) => ({ docs: [], error: (e as Error).message }));
        return [id, result] as const;
      }),
    );
    if (seq === viewDocsSeq) viewDocs = Object.fromEntries(results);
  }

  /** An item of the Feed is done when the user has seen it or moved it, a document from Later when it is read or archived. */
  const isDone = (d: DigestItem) => (d.from === 'feed' ? d.seen || d.location !== 'feed' : d.reading_progress >= 0.98 || d.location === 'archive');

  /** How much of the digest is done, and the reading time of the rest. */
  function digestSummary(items: DigestItem[]): string {
    const left = items.filter((d) => !isDone(d));
    const time = readingTime(left.reduce((n, d) => n + d.word_count * (1 - d.reading_progress), 0));
    return `${items.length - left.length} of ${items.length} done${time ? ` · ${time} left` : ''}`;
  }

  /** Runs an action of a section. After a key press, the focus stays with the section, also when it goes to the other list. */
  function edit(e: MouseEvent, section: HomeSection, action: () => void) {
    const button = e.currentTarget as HTMLElement;
    action();
    focusAfterKey(e, () => (button.isConnected ? button : root.querySelector<HTMLElement>(`[data-key="${CSS.escape(section.key)}"] .edit`)));
  }

  /** The name for the buttons of a section. New users have views with the same names as built-in sections. */
  const nameOf = (section: HomeSection) => (section.view ? `${section.name} (view)` : section.name);

  // Escape closes a dialog first. The dialog can be gone when the key comes back up to the window, so look on its way down.
  let escapeIsForDialog = false;
  function onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape' && !escapeIsForDialog) app.editingHome = false;
  }

  const current = $derived(continuing[ci]);
  const quote = $derived(quotes[hi]);
  const total = $derived(app.locations.reduce((n, l) => n + (app.counts[l] ?? 0), 0));

  function openById(id: string) {
    app.openDocId = id;
  }
</script>

{#snippet mini<T extends Doc>(docs: T[], empty: string, done?: (doc: T) => boolean)}
  {#each docs as doc (doc.id)}
    <button class={['mini', done?.(doc) && 'done']} onclick={() => app.open(doc)}>
      <Cover {doc} />
      <span class="mt">
        <span class="t">{doc.title}</span>
        <span class="m">{doc.site_name ?? ''}{doc.word_count ? ` · ${readingTime(doc.word_count)}` : ''}</span>
      </span>
      {#if done?.(doc)}
        <span class="check" role="img" aria-label="Done" title="Done"><Check size={15} /></span>
      {:else}
        <span class="when">{relativeDate(doc.saved_at)}</span>
      {/if}
    </button>
  {:else}
    <div class="none">{empty}</div>
  {/each}
{/snippet}

{#snippet digestCard()}
  <div class="head">
    <CalendarDays size={14} /> <b>Daily Digest</b>
    {#if digest && 'items' in digest}<span class="sub">{dayInWords(digest.day)}</span>{/if}
  </div>
  {#if !digest}
    <div class="none">Loading…</div>
  {:else if 'error' in digest}
    <div class="none">Could not load the digest. {digest.error}</div>
  {:else if !digest.items.length}
    <div class="none">Nothing for today. Subscribe to a feed or move something to Later.</div>
  {:else}
    <div class="sub">{digestSummary(digest.items)}</div>
    <div class="parts">
      {@render digestPart('From your feed', digest.items.filter((d) => d.from === 'feed'))}
      {@render digestPart('From Later', digest.items.filter((d) => d.from === 'later'))}
    </div>
  {/if}
{/snippet}

{#snippet reviewCard()}
  <div class="head"><GalleryHorizontalEnd size={14} /> <b>Daily review</b></div>
  {#if !review}
    <div class="none">Loading…</div>
  {:else if 'error' in review}
    <div class="none">{review.offline ? 'The review needs a connection.' : `Could not load the review. ${review.error}`}</div>
  {:else if !review.items.length}
    <div class="none">Nothing to review today. Your highlights come back here, a few each day: first two days after you make them, and then at longer intervals.</div>
  {:else if !toReview.length}
    <div class="none">Done for today.</div>
  {:else}
    <button class="q" onclick={() => app.navigate({ kind: 'review' })}>
      <span class="sub">{toReview.length} {toReview.length === 1 ? 'highlight' : 'highlights'} to review</span>
      {#if toReview[0].image}<HighlightImage h={toReview[0]} />{/if}
      <span class="ht">{toReview[0].text}</span>
      <cite>{toReview[0].doc_title}</cite>
    </button>
    <button class="btn primary start" onclick={() => app.navigate({ kind: 'review' })}><Play size={13} /> Review</button>
  {/if}
{/snippet}

{#snippet digestPart(name: string, items: DigestItem[])}
  {#if items.length}
    <div class="part">
      <h3 class="part-name">{name}</h3>
      {@render mini(items, '', isDone)}
    </div>
  {/if}
{/snippet}

{#snippet viewCard(section: HomeSection, result: { docs: Doc[]; error?: string } | undefined)}
  <div class="head">
    <span>{section.view?.icon || '🔎'}</span> <b>{section.name}</b><span class="spacer"></span>
    <button class="link" onclick={() => section.view && app.navigate({ kind: 'view', id: section.view.id })}>See all</button>
  </div>
  {#if !result}
    <div class="none">Loading…</div>
  {:else if result.error}
    <div class="none">Could not load this view. {result.error}</div>
  {:else}
    {@render mini(result.docs, 'No documents match this view.')}
  {/if}
{/snippet}

{#snippet editButton(section: HomeSection, label: string, Icon: typeof ArrowUp, action: () => void)}
  <button class="icon-btn edit" title={`${label}: ${nameOf(section)}`} aria-label={`${label}: ${nameOf(section)}`} onclick={(e) => edit(e, section, action)}>
    <Icon size={15} />
  </button>
{/snippet}

<svelte:window onkeydowncapture={() => (escapeIsForDialog = !!document.querySelector('.overlay'))} onkeydown={onKeyDown} />

<div class="home" bind:this={root}>
  <header>
    <div class="mark"><Sparkles size={18} /></div>
    <div>
      <div class="eyebrow screen-title">Home</div>
      <h1>{greeting()}</h1>
    </div>
    <span class="spacer"></span>
    {#if editing}<button class="btn" onclick={() => (resetting = true)}>Reset</button>{/if}
    <button
      class={['btn', editing && 'primary']}
      disabled={!loaded || !app.viewsLoaded}
      onclick={(e) => {
        const button = e.currentTarget;
        app.editingHome = !editing;
        focusAfterKey(e, () => button);
      }}>{editing ? 'Done' : 'Edit Home'}</button
    >
  </header>

  {#if loaded}
    <div class="grid">
      {#each app.home.shown as section, i (section.key)}
        <section class={['card', section.key === 'recent' && 'wide', section.key === 'digest' && 'full']} data-key={section.key}>
          {#if editing}
            <div class="edit-bar">
              {#if i > 0}{@render editButton(section, 'Move up', ArrowUp, () => app.moveSection(section, -1))}{/if}
              {#if i < app.home.shown.length - 1}{@render editButton(section, 'Move down', ArrowDown, () => app.moveSection(section, 1))}{/if}
              {@render editButton(section, 'Hide', EyeOff, () => app.showSection(section, false))}
            </div>
          {/if}
          <!-- While the user edits Home, a click must not open a document. -->
          <div class={['content', editing && 'dim']} inert={editing}>
            {#if section.key === 'digest'}
              {@render digestCard()}
            {:else if section.key === 'review'}
              {@render reviewCard()}
            {:else if section.key === 'continue'}
              <div class="head">
                <BookOpen size={14} /> <b>Continue reading</b>
                <span class="spacer"></span>
                {#if continuing.length > 1}
                  <button class="icon-btn sm" title="Previous document" aria-label="Previous document" onclick={() => (ci = (ci - 1 + continuing.length) % continuing.length)}><ChevronLeft size={14} /></button>
                  <span class="of">{ci + 1} of {continuing.length}</span>
                  <button class="icon-btn sm" title="Next document" aria-label="Next document" onclick={() => (ci = (ci + 1) % continuing.length)}><ChevronRight size={14} /></button>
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
            {:else if section.key === 'quote'}
              <div class="head">
                <Quote size={14} /> <b>Highlight of the day</b>
                <span class="spacer"></span>
                {#if quotes.length > 1}
                  <button class="icon-btn sm" title="Another one" onclick={() => (hi = (hi + 1) % quotes.length)}><RefreshCw size={13} /></button>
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
            {:else if section.key === 'library'}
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
            {:else if section.key === 'recent'}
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
                  <div class="none tall">{#if app.keyOf('everywhere.add')}Press <kbd>{app.keyOf('everywhere.add')}</kbd> to save your first link.{:else}Save your first link with “Add link”.{/if}</div>
                {/each}
              </div>
            {:else if section.key === 'feed'}
              <div class="head">
                <Radio size={14} /> <b>New in Feed</b><span class="spacer"></span>
                <button class="link" onclick={() => app.navigate({ kind: 'feed', unseenOnly: true })}>See all</button>
              </div>
              {@render mini(feed.slice(0, 4), 'No unseen feed items.')}
            {:else if section.key === 'highlighted'}
              <div class="head">
                <Highlighter size={14} /> <b>Recently highlighted</b><span class="spacer"></span>
                <button class="link" onclick={() => app.navigate({ kind: 'highlights' })}>See all</button>
              </div>
              {#each highlights.slice(0, 3) as h (h.id)}
                <button class="hl" onclick={() => openById(h.doc_id)}>
                  {#if h.image}<HighlightImage {h} />{/if}
                  <span class="ht">{h.text}</span>
                  <span class="m">{h.doc_title}</span>
                </button>
              {:else}
                <div class="none">No highlights.</div>
              {/each}
            {:else if section.view}
              {@render viewCard(section, viewDocs[section.view.id])}
            {/if}
          </div>
        </section>
      {/each}
    </div>

    {#if editing}
      <div class="card off">
        <h2>Not on Home</h2>
        {#each app.home.hidden as section (section.key)}
          <div class="off-row" data-key={section.key}>
            <span class="name">{section.name}</span>
            {#if section.view}<span class="kind">View</span>{/if}
            <button class="btn edit" title={`Show: ${nameOf(section)}`} aria-label={`Show: ${nameOf(section)}`} onclick={(e) => edit(e, section, () => app.showSection(section, true))}>Show</button>
          </div>
        {:else}
          <div class="none">All sections and views are on Home.</div>
        {/each}
      </div>
    {:else if app.viewsLoaded && !app.home.shown.length}
      <div class="card none tall">Home has no sections. Choose Edit Home to add some.</div>
    {/if}
  {/if}
</div>

{#if resetting}
  <ConfirmDialog title="Reset Home" action="Reset" onconfirm={async () => app.resetHome()} onclose={() => (resetting = false)}>
    <p>The sections go back to the default order, and the hidden built-in sections come back. The views that are on Home stay there.</p>
  </ConfirmDialog>
{/if}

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
    border: 1px solid var(--accent-line);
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
  }
  .content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .content.dim {
    opacity: 0.5;
  }
  .edit-bar {
    display: flex;
    justify-content: flex-end;
    gap: 2px;
    margin: -6px -6px 6px;
  }
  .off {
    margin-top: 12px;
    padding: 14px;
  }
  h2 {
    margin: 0 0 6px;
    font-size: 14px;
  }
  .off-row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 5px 0;
  }
  .off-row .kind {
    flex: 1;
    font-size: 11.5px;
    color: var(--faint);
  }
  .off-row .btn {
    margin-left: auto;
  }
  .off-row .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wide {
    grid-column: span 2;
  }
  .full {
    grid-column: 1 / -1;
  }
  /* One part alone takes the whole width. */
  .parts {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 4px 28px;
    margin-top: 6px;
  }
  .part {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .part-name {
    margin: 0;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--muted);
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
    background: var(--track);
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
    color: var(--quote);
  }
  cite {
    font-style: normal;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .start {
    align-self: flex-start;
    margin-top: 8px;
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
    background: var(--well);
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
    /* Room for the focus ring, which the edge would cut off. */
    margin: -4px -4px 0;
    padding: 4px;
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
  .mini.done > .mt {
    opacity: var(--done-text);
  }
  .check {
    display: grid;
    color: var(--ok);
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
    border-left: 2px solid var(--gold);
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
    .of {
      white-space: nowrap;
    }
  }
  /* Next to the sidebar the card is too narrow for a cover beside the button. */
  @media (min-width: 761px) and (max-width: 899px) {
    .now :global(.cover) {
      width: 72px;
    }
  }
  @media (max-width: 760px) {
    .home {
      padding: 10px 10px 20px;
    }
    .mark {
      display: none;
    }
    header {
      gap: 8px;
      margin-top: 0;
    }
    h1 {
      font-size: 19px;
    }
    .grid {
      grid-template-columns: minmax(0, 1fr);
      gap: 10px;
    }
    .wide {
      grid-column: auto;
    }
    .edit-bar {
      margin: -6px -6px 0;
    }
  }
</style>
