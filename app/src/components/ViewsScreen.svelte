<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { app } from '../lib/state.svelte';
  import type { SavedView } from '../lib/types';
  import { focusAfterKey } from '../lib/util';
  import { ArrowDown, ArrowUp, House, Pin, Trash2 } from '@lucide/svelte';

  let name = $state('');
  let query = $state('');

  const fields: [string, string][] = [
    ['tag', 'A document tag. tag:favorite, tag__not:work, tag__exists:false'],
    ['location', 'inbox, later, shortlist, archive or feed'],
    ['feed', 'true for Feed items, false for Library documents'],
    ['seen', 'true or false'],
    ['shared', 'true for documents with a public link'],
    ['type', 'article, pdf or rss'],
    ['title, author, site, url, note', 'Text. Use __contains for a part of the text'],
    ['domain', 'A part of the address. domain:substack.com'],
    ['words', 'The length of the text. words__lt:1200'],
    ['progress', 'Percentage read. progress__gt:0 AND progress__lt:98'],
    ['furthest', 'Percentage that you read, also after you went back. furthest__gte:98'],
    ['highlights', 'The number of highlights. highlights__gt:0'],
    ['status', 'processing, ready or failed. status:failed, status__not:ready'],
    ['import', 'Documents that came from an import. import__exists:true, or import:3 for one import'],
    ['topic', 'A topic of a document. topic:ai also has the documents of ai/agents. topic__exists:false'],
    ['kind', 'essay, how-to, reference, paper, book, news, project, digest, story, recipe, discussion or other'],
    ['language', 'Two letters. language:en'],
    ['problem', 'What is wrong with the text: any, captcha, paywall, not-found, empty, wrong-format or duplicate. problem:any'],
    ['organized', 'true for documents that an organize token has looked at'],
    ['organize_version', 'The version of the instructions it had. organize_version__lt:2'],
    ['saved, updated, published, opened', 'A date (2026-01-31) or an age (3d, 2w, 6m, 1y). saved__gt:2w means saved in the last 2 weeks'],
  ];
  const examples = [
    'tag:favorite',
    'feed:true AND title__contains:"rust"',
    '(location:later OR location:shortlist) AND words__lt:1500',
    'type:pdf AND highlights__gt:0',
    'feed:false AND saved__lt:6m AND progress:0',
  ];

  async function create(e: Event) {
    e.preventDefault();
    if (name.trim() && query.trim()) await app.createView(name.trim(), query.trim());
  }

  function moveView(e: MouseEvent, view: SavedView, other: SavedView, after: boolean) {
    app.moveView(view.id, other.id, after);
    // The first and the last view have only one of the two buttons.
    const button = e.currentTarget as HTMLElement;
    const row = button.closest('.row');
    focusAfterKey(e, () => (button.isConnected ? button : row?.querySelector<HTMLElement>('.move')));
  }
</script>

<!-- `other` is the view on that side. The first and the last view have none, and an empty place keeps the buttons in line. -->
{#snippet move(label: string, Icon: typeof ArrowUp, view: SavedView, other: SavedView | undefined, after: boolean)}
  {#if other}
    <button class="icon-btn move" title={`${label}: ${view.name}`} aria-label={`${label}: ${view.name}`} onclick={(e) => moveView(e, view, other, after)}>
      <Icon size={15} />
    </button>
  {:else}
    <span class="no-btn"></span>
  {/if}
{/snippet}

<div class="view card">
  <header>
    <div class="eyebrow screen-title">Library</div>
    <h1 class="screen-title">Filtered views</h1>
    <p>A filtered view is a saved query over your Library and Feed. Pin a view to the sidebar or to Home. The order here is also the order in the sidebar.</p>
  </header>
  <div class="body">
    <form onsubmit={create}>
      <input class="input name" bind:value={name} placeholder="Name" />
      <input class="input query" bind:value={query} placeholder="Query, for example tag:favorite AND words__lt:1500" spellcheck="false" />
      <button class="btn primary" disabled={!name.trim() || !query.trim()}>Create view</button>
    </form>

    <div class="list">
      {#each app.views as view, i (view.id)}
        <div class="row">
          <span class="emoji">{view.icon || '🔎'}</span>
          <button class="info" onclick={() => app.navigate({ kind: 'view', id: view.id })}>
            <b>{view.name}</b>
            <code>{view.query}</code>
          </button>
          {@render move('Move up', ArrowUp, view, app.views[i - 1], false)}
          {@render move('Move down', ArrowDown, view, app.views[i + 1], true)}
          <button class={['icon-btn', view.pinned && 'active']} title="Show in the sidebar" onclick={() => app.updateView(view.id, { pinned: !view.pinned })}>
            <Pin size={15} />
          </button>
          <button class={['icon-btn', view.on_home && 'active']} title="Show on Home" onclick={() => app.showOnHome(view, !view.on_home)}>
            <House size={15} />
          </button>
          <button class="icon-btn" title="Delete" onclick={() => connection.mayChange() && confirm(`Delete the view "${view.name}"?`) && app.removeView(view.id)}><Trash2 size={15} /></button>
        </div>
      {/each}
    </div>

    <h2>Query reference</h2>
    <p>
      Write terms as <code>field:value</code> or <code>field__operator:value</code>. Join terms with <code>AND</code>, <code>OR</code>, <code>NOT</code> and
      parentheses. Terms with no word between them are joined with AND. Put quotes around a value that has spaces. A word with no field searches the title.
    </p>
    <p>Operators: <code>__contains</code>, <code>__not</code>, <code>__gt</code>, <code>__gte</code>, <code>__lt</code>, <code>__lte</code>, <code>__exists</code>.</p>
    <table class="stack">
      <tbody>
        {#each fields as [f, d]}
          <tr><td><code>{f}</code></td><td>{d}</td></tr>
        {/each}
      </tbody>
    </table>
    <h2>Examples</h2>
    <div class="examples">
      {#each examples as ex}
        <button onclick={() => app.navigate({ kind: 'search', q: ex })}><code>{ex}</code></button>
      {/each}
    </div>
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
  p {
    margin: 0 0 8px;
    color: var(--muted);
    line-height: 1.6;
    max-width: 760px;
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: 16px 20px 40px;
    user-select: text;
    -webkit-user-select: text;
  }
  form {
    display: flex;
    gap: 8px;
    margin-bottom: 14px;
  }
  form .name {
    width: 200px;
  }
  form .query,
  code {
    font-family: var(--mono);
    font-size: 12.5px;
  }
  form .btn {
    height: 34px;
  }
  code {
    color: var(--query);
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 7px 8px;
    border-radius: 9px;
  }
  .row:hover {
    background: var(--panel-hover);
  }
  .emoji {
    width: 24px;
    text-align: center;
    font-size: 15px;
  }
  .no-btn {
    width: 30px;
  }
  .info {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    text-align: left;
  }
  .info code {
    color: var(--faint);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  table {
    border-collapse: collapse;
    max-width: 860px;
  }
  td {
    padding: 6px 16px 6px 0;
    border-top: 1px solid var(--border);
    vertical-align: top;
    color: var(--muted);
  }
  td:first-child {
    white-space: nowrap;
  }
  .examples {
    display: grid;
    gap: 4px;
    justify-items: start;
  }
  .examples button {
    padding: 5px 9px;
    border-radius: 7px;
    border: 1px solid var(--border);
  }
  .examples button:hover {
    border-color: var(--accent);
  }
  @media (max-width: 760px), (pointer: coarse) {
    .no-btn {
      width: 40px;
    }
  }
  @media (max-width: 760px) {
    header {
      padding: 10px 14px;
    }
    .body {
      padding: 14px 14px 30px;
    }
    form {
      flex-wrap: wrap;
    }
    form .name {
      width: 100%;
    }
    .row {
      flex-wrap: wrap;
      justify-content: flex-end;
      gap: 0 4px;
      padding: 7px 0;
    }
    .row + .row {
      border-top: 1px solid var(--border);
      border-radius: 0;
    }
    .info {
      flex-basis: calc(100% - 40px);
    }
    code {
      overflow-wrap: anywhere;
    }
    .examples button {
      text-align: left;
    }
  }
</style>
