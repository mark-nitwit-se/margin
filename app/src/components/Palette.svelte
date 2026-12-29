<script lang="ts">
  import { flushSync, onMount } from 'svelte';
  import { api } from '../lib/api';
  import { app, LOCATION_LABEL, MODES } from '../lib/state.svelte';
  import { THEMES } from '../lib/theme';
  import { player } from '../lib/player.svelte';
  import { faster, slower } from '../lib/speech';
  import { FIND_KEY, PRINT_KEY } from '../lib/util';
  import { LAYOUTS, nextLayout } from '../lib/pages';
  import Dialog from './Dialog.svelte';
  import type { Doc, Layout, LibraryMode, Theme } from '../lib/types';
  import { FileText, Search, Zap } from '@lucide/svelte';

  let { onupload }: { onupload: () => void } = $props();

  interface Command {
    label: string;
    keys?: string;
    run: () => void;
  }

  let q = $state('');
  let index = $state(0);
  let docs = $state<Doc[]>([]);
  let input: HTMLInputElement;
  let timer: ReturnType<typeof setTimeout>;

  const current = app.current;
  /** What there is to do about reading aloud. */
  function listenCommands(): Command[] {
    if (!app.openDocId || !app.reader?.canListen) return [];
    if (!player.supported) return [{ label: 'This device cannot read aloud', run: () => app.toast('This device cannot read aloud') }];
    const label = { idle: 'Listen', playing: 'Pause listening', paused: 'Go on listening' }[player.state];
    const { rate } = player;
    return [
      { label, keys: app.keyOf('reading.listen'), run: () => app.reader?.listen() },
      ...(player.state === 'idle' ? [] : [{ label: 'Stop listening', run: () => player.stop() }]),
      ...(faster(rate) > rate ? [{ label: `Listen faster (${faster(rate)}×)`, run: () => app.setSpeechRate(faster(rate)) }] : []),
      ...(slower(rate) < rate ? [{ label: `Listen slower (${slower(rate)}×)`, run: () => app.setSpeechRate(slower(rate)) }] : []),
    ];
  }

  const commands: Command[] = [
    { label: 'Add a link', keys: app.keyOf('everywhere.add'), run: () => (app.addOpen = true) },
    { label: 'Upload a PDF', keys: app.keyOf('everywhere.upload'), run: () => onupload() },
    ...(app.canEditMetadata(current) ? [{ label: 'Edit metadata', keys: app.keyOf(app.openDocId ? 'reading.metadata' : 'lists.metadata'), run: () => app.editMetadata(current) }] : []),
    ...(app.openDocId && app.reader?.canFind ? [{ label: 'Find in document', keys: app.keyOf('reading.find') || FIND_KEY, run: () => app.reader?.find() }] : []),
    ...listenCommands(),
    ...(app.openDocId && app.reader?.jumpLabel ? [{ label: app.reader.jumpLabel, keys: app.keyOf('reading.furthest'), run: () => app.reader?.jump() }] : []),
    ...(app.openDocId && app.reader?.canSetFurthest ? [{ label: 'Set furthest place here', keys: app.keyOf('reading.setFurthest'), run: () => app.reader?.setFurthest() }] : []),
    ...(app.openDocId && app.reader?.canPage ? (Object.keys(LAYOUTS) as Layout[]).filter((l) => l !== app.settings.layout).map((l) => ({ label: `Layout: ${LAYOUTS[l]}`, keys: l === nextLayout(app.settings.layout) ? app.keyOf('reading.layout') : '', run: () => app.reader?.setLayout(l) })) : []),
    ...(app.openDocId && app.reader?.otherPdfView ? [{ label: { pages: 'Show the pages of the PDF', text: 'Show the text of the PDF' }[app.reader.otherPdfView], keys: app.keyOf('reading.pdfText'), run: () => app.reader?.otherPdfView && app.reader.showPdf(app.reader.otherPdfView) }] : []),
    ...(app.openDocId && app.reader?.canPrint ? [{ label: 'Print', keys: app.keyOf('reading.print') || PRINT_KEY, run: () => app.reader?.print() }] : []),
    ...(app.openDocId && app.reader?.canPrint === 'article' ? [{ label: 'Print without annotations', run: () => app.reader?.print(true) }] : []),
    ...(app.openDocId && app.reader?.canFetchAgain ? [{ label: 'Fetch again', keys: app.keyOf('reading.fetchAgain'), run: () => app.reader?.fetchAgain() }] : []),
    ...(app.openDocId && current && !current.deleted_at ? [{ label: 'Share highlights…', keys: app.keyOf('reading.share'), run: () => app.openShare(current) }] : []),
    ...(app.openDocId && app.canDescribe(current)
      ? [
          { label: 'Edit summary and topics', keys: app.keyOf('reading.describe'), run: () => app.describe(current) },
          { label: 'What the job changed', keys: app.keyOf('reading.jobLog'), run: () => app.openLog(current) },
        ]
      : []),
    ...(app.hasNeighbour(1) ? [{ label: 'Next document', keys: app.keyOf('reading.nextDocument'), run: () => app.openNeighbour(1) }] : []),
    ...(app.hasNeighbour(-1) ? [{ label: 'Previous document', keys: app.keyOf('reading.previousDocument'), run: () => app.openNeighbour(-1) }] : []),
    ...(app.canBulk ? [{ label: 'Bulk actions', keys: app.keyOf('lists.bulk'), run: () => app.openBulk() }] : []),
    { label: 'Go to Home', run: () => app.navigate({ kind: 'home' }) },
    { label: 'Edit Home', run: () => app.editHome() },
    ...app.locations.map((l) => ({ label: `Go to ${LOCATION_LABEL[l]}`, run: () => app.navigate({ kind: 'library', location: l }) })),
    { label: 'Go to Feed', run: () => app.navigate({ kind: 'feed', unseenOnly: true }) },
    { label: 'Go to Topics', keys: app.keyOf('everywhere.topics'), run: () => app.navigate({ kind: 'topics' }) },
    { label: 'Go to Highlights', run: () => app.navigate({ kind: 'highlights' }) },
    ...(app.settings.dailyReview ? [{ label: 'Daily review', keys: app.keyOf('everywhere.review'), run: () => app.navigate({ kind: 'review' }) }] : []),
    { label: 'Go to Trash', run: () => app.navigate({ kind: 'trash' }) },
    { label: 'Manage feeds', run: () => app.navigate({ kind: 'feeds' }) },
    { label: 'Import from another app', run: () => app.openImport() },
    { label: 'Export…', run: () => app.navigate({ kind: 'settings', section: 'export' }) },
    { label: 'Shared documents', run: () => app.navigate({ kind: 'settings', section: 'shares' }) },
    { label: 'Copy images of older articles', run: () => app.navigate({ kind: 'settings', section: 'images' }) },
    { label: 'Open Settings', run: () => app.navigate({ kind: 'settings' }) },
    { label: `Your account (${app.user?.name})`, run: () => app.navigate({ kind: 'settings', tab: 'account' }) },
    { label: 'API tokens', run: () => app.navigate({ kind: 'settings', tab: 'account', section: 'tokens' }) },
    { label: 'Organize: what the job wrote', run: () => app.navigate({ kind: 'settings', tab: 'account', section: 'organize' }) },
    ...(app.isAdmin ? [{ label: 'Manage people', run: () => app.navigate({ kind: 'settings', tab: 'people' }) }] : []),
    { label: 'Sign out', run: () => app.askSignOut() },
    { label: 'Undo', keys: app.keyOf('everywhere.undo'), run: () => app.undo() },
    { label: 'Show keyboard shortcuts', keys: app.keyOf('everywhere.help'), run: () => (app.helpOpen = true) },
    { label: 'Change keyboard shortcuts', run: () => app.navigate({ kind: 'settings', tab: 'keyboard' }) },
    ...(Object.keys(MODES) as LibraryMode[]).map((m) => ({ label: `Library mode: ${MODES[m].label} (${MODES[m].blurb})`, run: () => app.setLibraryMode(m) })),
    ...(Object.keys(THEMES) as Theme[]).map((theme) => ({ label: `Theme: ${THEMES[theme]}`, run: () => app.updateSettings({ theme }) })),
    ...app.views.map((v) => ({ label: `View: ${v.name}`, run: () => app.navigate({ kind: 'view', id: v.id }) })),
    { label: 'Manage filtered views', run: () => app.navigate({ kind: 'views' }) },
    ...app.folders.map((f) => ({ label: `Feed folder: ${f.name}`, run: () => app.navigate({ kind: 'feed', folder: f.name, unseenOnly: false }) })),
    ...app.feeds.map((f) => ({ label: `Feed: ${f.title}`, run: () => app.navigate({ kind: 'feed', feedId: f.id, unseenOnly: false }) })),
    ...app.tags.map((t) => ({ label: `Tag: ${t.name}`, run: () => app.navigate({ kind: 'tag', tag: t.name }) })),
  ];

  const matches = $derived(commands.filter((c) => c.label.toLowerCase().includes(q.trim().toLowerCase())).slice(0, q ? 6 : 9));
  const total = $derived(matches.length + docs.length + (q.trim() ? 1 : 0));

  onMount(() => input.focus());

  function onInput() {
    index = 0;
    clearTimeout(timer);
    const query = q.trim();
    if (!query) return (docs = []);
    timer = setTimeout(async () => {
      try {
        docs = await api.docs({ q: query, limit: 6 });
      } catch {}
    }, 150);
  }

  function close() {
    app.paletteOpen = false;
  }

  function choose(i: number) {
    // They belong to the palette, which is gone in the next step.
    const [command, doc, words] = [matches[i], docs[i - matches.length], q.trim()];
    // The page behind is inert until the palette is gone, and then nothing there can get the focus.
    flushSync(close);
    if (command) command.run();
    else if (doc) app.open(doc);
    else app.navigate({ kind: 'search', q: words });
  }

  function onkey(e: KeyboardEvent) {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      index = (index + 1) % Math.max(1, total);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      index = (index - 1 + total) % Math.max(1, total);
    } else if (e.key === 'Enter' && total && !(e.target as HTMLElement).closest('button')) {
      // A button with the focus does its own work.
      e.preventDefault();
      choose(index);
    }
  }
</script>

<Dialog label="Command palette" name="palette" onclose={close} {onkey}>
  <div class="top">
    <Search size={16} />
    <input bind:this={input} bind:value={q} oninput={onInput} placeholder="Type a command or search your library…" spellcheck="false" />
    <kbd>esc</kbd>
  </div>
  <div class="results">
    {#each matches as c, i}
      <button class={{ on: i === index }} onmousemove={() => (index = i)} onclick={() => choose(i)}>
        <Zap size={14} /> <span>{c.label}</span>
        {#if c.keys}<kbd>{c.keys}</kbd>{/if}
      </button>
    {/each}
    {#each docs as d, j}
      {const i = $derived(matches.length + j)}
      <button class={{ on: i === index }} onmousemove={() => (index = i)} onclick={() => choose(i)}>
        <FileText size={14} /> <span>{d.title}</span>
        <em>{d.site_name ?? ''}</em>
      </button>
    {/each}
    {#if q.trim()}
      {const i = $derived(matches.length + docs.length)}
      <button class={{ on: i === index }} onmousemove={() => (index = i)} onclick={() => choose(i)}>
        <Search size={14} /> <span>Search for “{q.trim()}”</span>
      </button>
    {/if}
  </div>
</Dialog>

<style>
  .top {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 14px;
    height: 50px;
    border-bottom: 1px solid var(--border);
    color: var(--muted);
  }
  input {
    flex: 1;
    background: none;
    border: none;
    outline: none;
    font-size: 15px;
  }
  .results {
    max-height: 380px;
    overflow-y: auto;
    padding: 6px;
    display: grid;
  }
  button {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 34px;
    padding: 0 10px;
    border-radius: 8px;
    text-align: left;
    color: var(--menu);
  }
  button :global(svg) {
    color: var(--faint);
    flex: none;
  }
  button span {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  button.on {
    background: var(--accent-soft);
    color: var(--strong);
  }
  button.on :global(svg) {
    color: var(--accent);
  }
  em {
    font-style: normal;
    font-size: 11.5px;
    color: var(--faint);
  }
  /* Leaves a part of the screen free, because a tap beside the palette closes it. */
  @media (max-width: 760px) {
    .results {
      max-height: calc(80vh - 80px);
      max-height: calc(80dvh - 80px);
    }
    input {
      min-width: 0;
      height: 100%;
    }
  }
</style>
