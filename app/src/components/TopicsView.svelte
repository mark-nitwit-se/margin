<script lang="ts">
  import { ChevronRight, EllipsisVertical, Plus, TriangleAlert } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { api } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { groupTopics, PROBLEM_NAMES, type TopicGroup } from '../lib/organize';
  import { app, NO_TOPIC, problemQuery } from '../lib/state.svelte';
  import { sync } from '../lib/sync.svelte';
  import type { Topic } from '../lib/types';
  import { documents, focusAfterKey } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';

  const LOOK: [id: string, name: string][] = [...PROBLEM_NAMES, [NO_TOPIC, 'No topic']];

  let q = $state('');
  let sort = $state<'name' | 'count'>('name');
  let error = $state('');
  let totals = $state.raw<Map<string, number> | null>(null);
  let facts = $state.raw<{ done: number; all: number } | null>(null);
  /** How many documents need a look, by problem. Null if nobody can say now. */
  let look = $state.raw<Record<string, number | null> | null>(null);
  /** The documents without a topic. Only the server can count them, so not with each sync. */
  let noTopic = $state<number | null>(null);
  /** The topic whose actions are open. */
  let actionsOf = $state('');
  let deleting = $state.raw<Topic | null>(null);
  /** Null when the screen is gone. */
  let view = $state.raw<HTMLElement | null>(null);

  let asked = 0;
  async function load() {
    const n = ++asked;
    const why = await app.loadTopics();
    if (n === asked) error = why;
  }

  let counted = 0;
  /** The numbers that the copy on this device has, and that the server gives only if there is no copy. */
  async function count() {
    const n = ++counted;
    const [t, f, ...found] = await Promise.all([api.topicTotals(), api.summaries(), ...PROBLEM_NAMES.map(([id]) => api.countMatches(problemQuery(id)))]);
    if (n !== counted) return;
    [totals, facts] = [t, f];
    look = Object.fromEntries(PROBLEM_NAMES.map(([id], i) => [id, found[i]]));
  }

  let countedNoTopic = 0;
  async function countNoTopic() {
    const n = ++countedNoTopic;
    const found = await api.countMatches(problemQuery(NO_TOPIC));
    if (n === countedNoTopic) noTopic = found;
  }

  $effect(() => {
    // Another device or the job can have changed them.
    void app.revision;
    void connection.away;
    untrack(load);
  });
  $effect(() => {
    // The copy has the last changes only after a sync.
    void [app.revision, sync.at, connection.away];
    untrack(count);
  });
  $effect(() => {
    // When the screen opens, and when the server is back and nobody could say the number until then.
    if (!connection.away && untrack(() => noTopic) === null) countNoTopic();
  });

  const groups = $derived(groupTopics(app.topics ?? [], totals, sort, q));
  const number = (id: string) => (id === NO_TOPIC ? noTopic : (look?.[id] ?? null));
  const needs = $derived(look && LOOK.filter(([id]) => number(id) !== 0));
  const inside = (name: string) => (app.topics ?? []).filter((t) => t.name.startsWith(`${name}/`)).length;
  const open = (topic: string) => app.navigate({ kind: 'topic', topic });

  const find = (selector: string, name: string) => view?.querySelector<HTMLElement>(`[data-topic="${CSS.escape(name)}"] ${selector}`);

  function toggle(e: MouseEvent, name: string) {
    actionsOf = actionsOf === name ? '' : name;
    const opened = !!actionsOf;
    focusAfterKey(e, () => find(opened ? '.actions button' : '.more', name) ?? null);
  }

  function edit(topic: Topic | null, first: 'name' | 'description' = 'name') {
    if (connection.mayChange()) app.topicEditing = { topic, first, inside: topic ? inside(topic.name) : 0, onclose: (changed, name) => back(changed, name ?? topic?.name) };
  }

  /**
   * After a dialog, which is closed already. The focus goes back to the topic, or to the button for a new one. The answer of the server
   * can come late, when the user is on another screen, in another dialog or in a field: then the focus stays there.
   */
  async function back(changed: boolean, name = '') {
    actionsOf = '';
    if (changed) {
      countNoTopic();
      count();
      await load();
    }
    await tick();
    if (!view?.isConnected || app.dialogOpen) return;
    const at = document.activeElement;
    const button = view.querySelector<HTMLElement>('.new');
    // The dialog gives the focus back to the button that opened it, and that is no place where the user went.
    if (at && at !== document.body && at !== button) return;
    ((name && find('.more', name)) || button)?.focus();
  }

  /** By Escape. The key can have been pressed in the strip that goes away now. */
  function closeActions() {
    const name = actionsOf;
    actionsOf = '';
    find('.more', name)?.focus();
  }

  let deleted = false;
  async function remove() {
    const { name } = deleting!;
    await api.removeTopic(name);
    deleted = true;
    app.toast(`Deleted the topic ${name}`);
  }

  function closeDelete() {
    const [name, changed] = [deleting?.name, deleted];
    deleting = null;
    deleted = false;
    back(changed, name);
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && actionsOf && !app.dialogOpen && closeActions()} />

{#snippet row(topic: Topic, label: string, count: number | null)}
  <div class="topic" data-topic={topic.name}>
    <div class="line">
      <button class="open" onclick={() => open(topic.name)}>
        <span class="name"><b>{label}</b>{#if topic.made_by === 'machine'}<span class="by">added with a token</span>{/if}</span>
        {#if topic.description}<span class="about" dir="auto">{topic.description}</span>{/if}
      </button>
      {#if count !== null}<span class="n" title={documents(count)}>{count}</span>{/if}
      <button class="icon-btn more" aria-label={`Actions for ${topic.name}`} aria-expanded={actionsOf === topic.name} onclick={(e) => toggle(e, topic.name)}><EllipsisVertical size={16} /></button>
    </div>
    {#if actionsOf === topic.name}
      <div class="actions">
        <button class="btn" onclick={() => edit(topic)}>Rename</button>
        <button class="btn" onclick={() => edit(topic, 'description')}>Edit description</button>
        <button class="btn danger" onclick={() => connection.mayChange() && (deleting = topic)}>Delete</button>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet section(group: TopicGroup)}
  <div class="group">
    {#if group.topic}
      {@render row(group.topic, group.name, group.total)}
    {:else}
      <!-- Only topics inside it exist. Its list has the documents of all of them. -->
      <div class="topic">
        <div class="line">
          <button class="open" onclick={() => open(group.name)}><span class="name"><b>{group.name}</b></span></button>
          {#if group.total !== null}<span class="n" title={documents(group.total)}>{group.total}</span>{/if}
          <span class="gap"></span>
        </div>
      </div>
    {/if}
    {#if group.children.length}
      <div class="inside">
        {#each group.children as topic (topic.name)}{@render row(topic, topic.name, topic.count)}{/each}
      </div>
    {/if}
  </div>
{/snippet}

<div class="view card" bind:this={view}>
  <header>
    <div class="screen-title">
      <div class="eyebrow">Library</div>
      <h1>Topics</h1>
    </div>
    <input class="input" bind:value={q} placeholder="Filter topics…" aria-label="Filter topics" autocapitalize="off" spellcheck="false" />
    <div class="seg" role="group" aria-label="Sort">
      <button class={[sort === 'name' && 'on']} aria-pressed={sort === 'name'} onclick={() => (sort = 'name')}>Name</button>
      <button class={[sort === 'count' && 'on']} aria-pressed={sort === 'count'} onclick={() => (sort = 'count')}>Count</button>
    </div>
    <button class="btn new" onclick={() => edit(null)}><Plus size={14} /> New topic</button>
  </header>
  <div class="body">
    {#if facts?.all}<p class="facts">{facts.done.toLocaleString()} of {documents(facts.all)} {facts.done === 1 ? 'has' : 'have'} a summary.</p>{/if}
    {#if app.topicsLocal}<p class="facts" role="status">Descriptions show when the server is there.</p>{/if}

    {#if error && app.topics}<p class="facts" role="status">Margin could not load the topics again, so this list can be old. {error} <button class="again" onclick={load}>Try again</button></p>{/if}

    {#each groups as group (group.name)}
      {@render section(group)}
    {:else}
      {#if app.topics?.length}
        <div class="empty"><strong>No topic fits</strong><span>Try other words.</span></div>
      {:else if app.topics}
        <div class="empty"><strong>No topics yet</strong><span>A job can make them, or you can. How to set up the job is in Settings, Account, Organize.</span></div>
      {:else if error}
        <div class="empty" role="status"><strong>Margin could not load the topics</strong><span>{error}</span><button class="btn" onclick={load}>Try again</button></div>
      {/if}
    {/each}

    {#if needs && !q.trim() && (facts?.done || needs.some(([id]) => number(id)))}
      <h2 class="eyebrow">Needs a look</h2>
      {#each needs as [id, name] (id)}
        <button class="problem" onclick={() => app.navigate({ kind: 'problem', problem: id })}>
          <TriangleAlert size={14} class={id === NO_TOPIC ? 'quiet' : 'warn'} />
          <span>{name}</span>
          {#if number(id) !== null}<span class="n">{number(id)}</span>{/if}
          <ChevronRight size={15} class="quiet" />
        </button>
      {:else}
        <p class="facts">Nothing now.</p>
      {/each}
    {/if}
  </div>
</div>

{#if deleting}
  <ConfirmDialog title="Delete topic" action="Delete" danger hold onconfirm={remove} onclose={closeDelete}>
    <p>{deleting.count ? `${documents(deleting.count)} ${deleting.count === 1 ? 'loses' : 'lose'} the topic “${deleting.name}”.` : `No document has the topic “${deleting.name}”.`} {deleting.count ? `${deleting.count === 1 ? 'It stays' : 'They stay'} in your library.` : ''}</p>
    {#if inside(deleting.name)}<p>The topics inside it stay.</p>{/if}
    {#if deleting.made_by === 'machine'}<p>The job can add it again.</p>{/if}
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
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px 18px 12px;
    border-bottom: 1px solid var(--border);
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  .input {
    max-width: 320px;
    margin-right: auto;
  }
  .seg {
    flex: none;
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
  .body {
    flex: 1;
    overflow-y: auto;
    padding: 12px 18px 24px;
  }
  .facts {
    margin: 0 0 8px;
    color: var(--muted);
  }
  .again {
    color: var(--accent);
    font-weight: 600;
  }
  .group,
  .inside {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  .group {
    border-bottom: 1px solid var(--border);
    padding: 3px 0;
  }
  .inside {
    margin-left: 14px;
    padding-left: 8px;
    border-left: 1px solid var(--border);
  }
  .line {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .open {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 2px;
    padding: 7px 9px;
    border-radius: 8px;
    text-align: left;
  }
  .open:hover,
  .problem:hover {
    background: var(--panel-hover);
  }
  .name {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 10px;
  }
  b {
    font-weight: 620;
    overflow-wrap: anywhere;
  }
  .by {
    font-size: 11.5px;
    color: var(--faint);
  }
  .about {
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .n {
    flex: none;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  /* As wide as the button for the actions, so that the numbers are in one column. */
  .gap {
    flex: none;
    width: 30px;
  }
  .more,
  .new {
    flex: none;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 6px;
    padding: 2px 0 8px;
  }
  h2 {
    margin: 26px 0 6px;
  }
  .problem {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 8px 9px;
    border-radius: 8px;
    text-align: left;
  }
  .problem span:first-of-type {
    flex: 1;
  }
  .problem :global(.warn) {
    color: var(--warn);
  }
  .problem :global(.quiet) {
    color: var(--faint);
  }
  @media (max-width: 760px) {
    header {
      flex-wrap: wrap;
      gap: 8px;
      padding: 8px 12px;
    }
    .input {
      flex: 1 1 100%;
      max-width: none;
    }
    .new {
      margin-left: auto;
    }
    .body {
      padding: 10px 8px 24px;
    }
    .facts {
      padding: 0 9px;
    }
    h2 {
      padding: 0 9px;
    }
  }
  @media (max-width: 760px), (pointer: coarse) {
    .gap {
      width: 40px;
    }
  }
</style>
