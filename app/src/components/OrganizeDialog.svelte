<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { X } from '@lucide/svelte';
  import { api } from '../lib/api';
  import { characters, formOf, KIND_NAMES, languageName, MOST_SUMMARY, MOST_TOPICS, offeredTopics, organizeChanges, organizeProblem, PROBLEM_NAMES, topicName, topicProblem } from '../lib/organize';
  import { app } from '../lib/state.svelte';
  import type { Doc } from '../lib/types';
  import TopicFields from './TopicFields.svelte';

  let { doc }: { doc: Doc } = $props();

  // The values when the dialog opened. Only what is different from them is sent, so the rest stays that of the job.
  const before = untrack(() => formOf(doc));
  let form = $state({ ...before, topics: [...before.topics] });
  let find = $state('');
  /** The fields of a new topic, when they are open. */
  let fresh = $state<{ name: string; description: string } | null>(null);
  let busy = $state(false);
  let error = $state('');
  let topicError = $state('');
  let listError = $state('');
  let pressedBeside = false;
  let formEl: HTMLFormElement;
  let summary: HTMLTextAreaElement;
  let findField = $state<HTMLInputElement>();

  const changes = $derived(organizeChanges(before, form));
  const offered = $derived(offeredTopics(app.topics ?? [], form.topics, find));
  const full = $derived(form.topics.length >= MOST_TOPICS);
  const code = $derived(form.language.trim().toLowerCase());
  const language = $derived(/^[a-z]{2}$/.test(code) && languageName(code) !== code ? languageName(code) : '');

  onMount(async () => {
    summary.focus();
    listError = await app.loadTopics();
  });

  function close() {
    // Not a dialog that opened after this one.
    if (app.describing === doc) app.describing = null;
  }

  /** Closes without saving. Not while a save runs: its answer can be an error. */
  function cancel() {
    if (!busy) close();
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (busy) return;
    if (fresh) return addTopic();
    if (!Object.keys(changes).length) return close();
    error = organizeProblem(changes);
    if (error) return;
    busy = true;
    try {
      await app.organize(doc, changes);
      close();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  async function pick(name: string) {
    if (full || form.topics.includes(name)) return;
    form.topics.push(name);
    find = '';
    // The button that was pressed is gone.
    await tick();
    if (full) formEl.querySelector<HTMLElement>('.chosen button')?.focus();
    else findField?.focus();
  }

  async function drop(name: string) {
    form.topics = form.topics.filter((t) => t !== name);
    await tick();
    findField?.focus();
  }

  async function closeFresh() {
    fresh = null;
    topicError = '';
    await tick();
    findField?.focus();
  }

  /** The topic is on the server at once, also if the user cancels the dialog later. */
  async function addTopic() {
    if (busy || !fresh) return;
    const [name, description] = [topicName(fresh.name), fresh.description.trim().replace(/\s+/g, ' ')];
    topicError = topicProblem(name, description);
    if (topicError) return;
    busy = true;
    try {
      await api.addTopic(name, description);
      await app.loadTopics();
      fresh = null;
      await pick(name);
    } catch (err) {
      topicError = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') fresh && !busy ? closeFresh() : cancel();
    else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      formEl.requestSubmit();
    }
  }

  /** Enter takes the first topic of the list. It does not save the dialog. */
  function onFindKey(e: KeyboardEvent) {
    if (e.key !== 'Enter' || e.metaKey || e.ctrlKey || e.isComposing) return;
    e.preventDefault();
    if (find.trim() && offered.length) pick(offered[0].name);
  }
</script>

<svelte:window onkeydown={onKey} />

<!-- A click beside the dialog is the same as Escape. A drag that starts in a field and ends here is not a click. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && cancel()}
>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="organize-heading">
    <form bind:this={formEl} onsubmit={submit}>
      <h2 id="organize-heading">Edit summary and topics</h2>
      <p>What you change here stays yours: the job never changes it again.</p>
      <label>
        <span class="top"><span class="eyebrow">Summary</span><span class={['count', characters(form.summary.trim()) > MOST_SUMMARY && 'over']}>{characters(form.summary.trim()).toLocaleString('en')} of 2,000</span></span>
        <textarea class="input" rows="6" dir="auto" bind:this={summary} bind:value={form.summary}></textarea>
      </label>
      <div class="three">
        <label>
          <span class="eyebrow">Kind</span>
          <select class="input" bind:value={form.kind}>
            <option value="">None</option>
            {#each KIND_NAMES as [id, name] (id)}<option value={id}>{name}</option>{/each}
          </select>
        </label>
        <label>
          <span class="eyebrow">Problem</span>
          <select class="input" bind:value={form.problem}>
            <option value="">None</option>
            {#each PROBLEM_NAMES as [id, name] (id)}<option value={id}>{name}</option>{/each}
          </select>
        </label>
        <label>
          <span class="top"><span class="eyebrow">Language</span><span class="count">{language}</span></span>
          <input class="input" bind:value={form.language} maxlength="2" placeholder="en" autocomplete="off" autocapitalize="off" spellcheck="false" />
        </label>
      </div>
      <div class="topics" role="group" aria-label="Topics">
        <span class="top"><span class="eyebrow">Topics</span><span class="count">{form.topics.length} of {MOST_TOPICS}</span></span>
        {#if form.topics.length}
          <div class="chosen">
            {#each form.topics as name (name)}
              <button type="button" aria-label={`Remove the topic ${name}`} onclick={() => drop(name)}><span>{name}</span><X size={12} /></button>
            {/each}
          </div>
        {/if}
        {#if fresh}
          <div class="fresh">
            <TopicFields bind:name={fresh.name} bind:description={fresh.description} onenter={addTopic} />
            {#if topicError}<div class="err" role="alert">{topicError}</div>{/if}
            <div class="row">
              <button type="button" class="btn" disabled={busy} onclick={closeFresh}>Cancel</button>
              <button type="button" class="btn" disabled={busy || !fresh.name.trim()} onclick={addTopic}>Add the topic</button>
            </div>
          </div>
        {:else if !full}
          <div class="find">
            <input class="input" bind:this={findField} bind:value={find} onkeydown={onFindKey} placeholder="Find a topic" aria-label="Find a topic" autocomplete="off" autocapitalize="off" spellcheck="false" />
            <button type="button" class="btn" onclick={() => (fresh = { name: offered.some((t) => t.name === topicName(find)) ? '' : topicName(find), description: '' })}>New topic</button>
          </div>
          {#if offered.length}
            <div class="offered">
              {#each offered as t (t.name)}
                <button type="button" onclick={() => pick(t.name)}><b>{t.name}</b><span>{t.description}</span></button>
              {/each}
            </div>
          {:else if app.topics}
            <p>{find.trim() ? 'No topic fits.' : 'There are no other topics.'}</p>
          {:else if listError}
            <p role="status">Margin could not load the topics. {listError}</p>
          {/if}
        {/if}
      </div>
      {#if error}<div class="err" role="alert">{error}</div>{/if}
      <div class="row">
        <button type="button" class="btn" disabled={busy} onclick={cancel}>Cancel</button>
        <button class="btn primary" disabled={busy || !!fresh}>{busy && !fresh ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    padding-top: 7vh;
  }
  .dialog {
    max-height: 88vh;
    overflow-y: auto;
  }
  form {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    padding: 20px;
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: 16px;
  }
  p {
    color: var(--muted);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  label,
  .topics,
  .fresh {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 7px;
    min-width: 0;
  }
  .top {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
  }
  .count {
    font-size: 11.5px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .over,
  .err {
    color: var(--danger);
  }
  .three {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }
  .chosen {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .chosen button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    height: 26px;
    padding: 0 9px;
    border-radius: 999px;
    color: var(--accent);
    background: var(--accent-soft);
    font-size: 12px;
    font-weight: 600;
  }
  .chosen span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chosen :global(svg) {
    flex: none;
  }
  .fresh {
    gap: 12px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: 10px;
  }
  .find {
    display: flex;
    gap: 8px;
  }
  .find .input {
    flex: 1;
    min-width: 0;
  }
  .offered {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-auto-rows: max-content;
    max-height: 168px;
    overflow-y: auto;
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 4px;
  }
  .offered button {
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 6px 9px;
    border-radius: 7px;
    text-align: left;
  }
  .offered button:hover,
  .offered button:focus-visible {
    background: var(--panel-hover);
  }
  .offered b {
    flex: none;
    max-width: 100%;
    font-weight: 600;
  }
  .offered span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--muted);
    font-size: 12px;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  @media (max-width: 760px) {
    form {
      padding: 16px 14px;
    }
    .three {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .offered button {
      flex-wrap: wrap;
      gap: 0 10px;
    }
    .offered span {
      flex-basis: 100%;
    }
  }
</style>
