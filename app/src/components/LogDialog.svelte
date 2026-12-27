<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { api, LOG_ROWS } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { StuckError } from '../lib/order';
  import { entryBy, entryChanges } from '../lib/organize';
  import { app } from '../lib/state.svelte';
  import type { Doc, LogEntry } from '../lib/types';

  let props: { doc: Doc } = $props();
  // The property follows the state of the app, so it is null as soon as the dialog closes.
  const doc = untrack(() => props.doc);

  let log = $state.raw<LogEntry[]>([]);
  let loaded = $state(false);
  let more = $state(false);
  let busy = $state(false);
  /** An undo runs. The dialog stays open until its answer is here, because that can be an error. */
  let undoing = $state(false);
  let error = $state('');
  /** A change that does not get through is in the way of the undo. */
  let stuck = $state(false);
  /** What the last undo did. */
  let done = $state('');
  let pressedBeside = false;
  let closeButton: HTMLButtonElement;

  onMount(() => {
    closeButton.focus();
    load();
  });

  // The title can change while the dialog is open: by an undo here, or on another device.
  const title = $derived(app.latest(doc).title);

  /** The first part, or the part after what is there. */
  async function load(next = false) {
    busy = true;
    error = '';
    stuck = false;
    try {
      const part = await api.organizeLog(doc.id, next ? log.at(-1)?.id : undefined);
      // After an undo, the older entries that the user loaded stay.
      const older = next || part.length < LOG_ROWS ? [] : log.filter((e) => e.id < part.at(-1)!.id);
      log = next ? [...log, ...part] : [...part, ...older];
      if (!older.length) more = part.length === LOG_ROWS;
      loaded = true;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
  }

  function close() {
    if (!undoing && app.logOf === doc) app.logOf = null;
  }

  async function undo(entry: LogEntry) {
    if (busy || !connection.mayChange()) return;
    busy = undoing = true;
    error = done = '';
    stuck = false;
    try {
      const says = await app.undoOrganized(doc, entry);
      undoing = false;
      await load();
      done = says;
    } catch (e) {
      error = (e as Error).message;
      stuck = e instanceof StuckError;
    } finally {
      busy = undoing = false;
      closeButton?.focus();
    }
  }

  const when = (at: string) => new Date(at).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} />

<!-- The values are from a job or from the page, so each one is in a box of its own, apart from what Margin says. -->
{#snippet value(label: string, text: string)}
  <dt>{label}</dt>
  <dd>{#if text}<span class="value" dir="auto">{text}</span>{:else}<span class="none">Nothing</span>{/if}</dd>
{/snippet}

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && close()}
>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="log-heading">
    <div class="head">
      <h2 id="log-heading">What the job changed</h2>
      <p class="title" dir="auto">{title}</p>
      {#if done}<p class="done" role="status">{done}</p>{/if}
      {#if error}<div class="err" role="alert">{error}{#if stuck} <button class="show" onclick={() => app.showProblems()}>Show</button>{/if}</div>{/if}
    </div>
    <div class="entries">
      {#each log as entry (entry.id)}
        <article>
          <div class="who">
            <span>{when(entry.at)} · <b>{entryBy(entry)}</b></span>
            <button class="btn" disabled={busy} aria-label={`Undo the change of ${when(entry.at)}`} onclick={() => undo(entry)}>Undo</button>
          </div>
          {#each entryChanges(entry) as change (change.field)}
            <div class="change">
              <span class="eyebrow">{change.name}</span>
              <dl>
                {@render value('Before', change.before)}
                {@render value('After', change.after)}
              </dl>
            </div>
          {/each}
        </article>
      {:else}
        {#if loaded}<p>Nothing was changed yet.</p>{:else if !error}<p role="status">Loading…</p>{/if}
      {/each}
      {#if more}<div><button class="btn" disabled={busy} onclick={() => load(true)}>Show older changes</button></div>{/if}
    </div>
    <div class="row"><button class="btn" bind:this={closeButton} disabled={undoing} onclick={close}>Close</button></div>
  </div>
</div>

<style>
  .overlay {
    padding-top: 9vh;
  }
  .dialog {
    display: flex;
    flex-direction: column;
    max-height: 84vh;
  }
  .head {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    padding: 18px 20px 12px;
    border-bottom: 1px solid var(--border);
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
  }
  .title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .done {
    color: var(--text);
  }
  .err {
    color: var(--danger);
  }
  .show {
    padding: 2px 6px;
    color: var(--accent);
    font-weight: 600;
  }
  .entries {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-auto-rows: max-content;
    gap: 14px;
    padding: 14px 20px;
  }
  article {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 10px;
    padding-bottom: 14px;
    border-bottom: 1px solid var(--border);
  }
  .who {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    color: var(--muted);
  }
  .who span {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  b {
    color: var(--text);
    font-weight: 600;
  }
  .who .btn {
    color: var(--text);
  }
  .change {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 5px;
  }
  dl {
    display: grid;
    grid-template-columns: 48px minmax(0, 1fr);
    gap: 4px 10px;
    margin: 0;
    align-items: baseline;
  }
  dt {
    font-size: 12px;
    color: var(--muted);
  }
  dd {
    margin: 0;
    min-width: 0;
  }
  .value {
    display: block;
    max-height: 9em;
    overflow-y: auto;
    padding: 4px 9px;
    border-radius: 7px;
    background: var(--well);
    color: var(--detail);
    line-height: 1.5;
    white-space: pre-line;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
  .none {
    padding: 0 9px;
    color: var(--muted);
    font-style: italic;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    padding: 12px 20px;
    border-top: 1px solid var(--border);
  }
  @media (max-width: 760px) {
    .head,
    .entries,
    .row {
      padding-left: 14px;
      padding-right: 14px;
    }
  }
</style>
