<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type BulkAction, type ListParams } from '../lib/api';
  import { StuckError } from '../lib/order';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import { documents } from '../lib/util';
  import { Archive, Clock, Eye, EyeOff, Inbox, Star, Tag, Tags, Trash2, Undo2 } from '@lucide/svelte';

  let { list }: { list: ListParams } = $props();

  type Step = 'choose' | 'add_tag' | 'remove_tag' | 'confirm';

  /** Null until the server has counted. The list on the screen has at most 200 rows, so its length says nothing. */
  let count = $state<number | null>(null);
  /** The number in the question. Counted again for each question, because the list can change while the dialog is open. */
  let asked = $state<number | null>(null);
  let asking = 0;
  let step = $state<Step>('choose');
  let action = $state.raw<BulkAction | null>(null);
  let tag = $state('');
  let busy = $state(false);
  let error = $state('');
  /** The error is about a change that the user can look at. */
  let stuck = $state(false);
  let pressedBeside = false;
  let dialog: HTMLElement;

  const icons = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };
  /** Without the place where all documents of the list are already. */
  const places = $derived(app.locations.filter((l) => l !== list.location).map((to) => ({ to, Icon: icons[to] })));
  /** People type `#news` for the tag "news". But an import can bring a tag that really starts with the sign. */
  const cleanTag = $derived.by(() => {
    const typed = tag.trim().toLowerCase();
    return app.tags.some((t) => t.name === typed) ? typed : typed.replace(/^#/, '').trim();
  });

  const question = $derived.by(() => {
    if (!action || asked === null) return '';
    const docs = documents(asked);
    if ('move' in action) return `Move ${docs} to ${LOCATION_LABEL[action.move]}?`;
    if ('add_tag' in action) return `Add the tag "${action.add_tag}" to ${docs}?`;
    if ('remove_tag' in action) return `Remove the tag "${action.remove_tag}" from ${docs}?`;
    if ('seen' in action) return `Mark ${docs} as ${action.seen ? 'seen' : 'unseen'}?`;
    return 'delete' in action ? `Move ${docs} to the Trash?` : `Restore ${docs}?`;
  });
  const verb = $derived.by(() => {
    if (!action) return '';
    if ('move' in action) return 'Move';
    if ('add_tag' in action) return 'Add tag';
    if ('remove_tag' in action) return 'Remove tag';
    if ('seen' in action) return 'Mark';
    return 'delete' in action ? 'Delete' : 'Restore';
  });

  onMount(async () => {
    try {
      count = await api.countDocs(list);
    } catch (e) {
      error = (e as Error).message;
    }
  });

  // Each step starts on its field or its first button. After the click that led here: App takes the focus from a button then.
  $effect(() => {
    void [step, count === null, asked === null, !!error];
    const timer = setTimeout(() => dialog.querySelector<HTMLElement>('[data-first], .actions button, .cancel')?.focus());
    return () => clearTimeout(timer);
  });

  function close() {
    // Not a dialog that opened after this one.
    if (!busy && app.bulkList === list) app.bulkList = null;
  }

  /** One step back, and from the first step out of the dialog. Not while the action runs: its answer can be an error. */
  function back() {
    if (busy) return;
    error = '';
    stuck = false;
    // An answer that is on its way belongs to the question that closes now.
    asking++;
    if (step === 'choose') close();
    else if (step === 'confirm' && action && 'add_tag' in action) step = 'add_tag';
    else if (step === 'confirm' && action && 'remove_tag' in action) step = 'remove_tag';
    else step = 'choose';
  }

  async function choose(next: BulkAction) {
    action = next;
    step = 'confirm';
    asked = null;
    const id = ++asking;
    try {
      const n = await api.countDocs(list);
      if (id === asking) asked = count = n;
    } catch (e) {
      if (id === asking) error = (e as Error).message;
    }
  }

  function askTag(next: 'add_tag' | 'remove_tag') {
    tag = '';
    step = next;
  }

  function submitTag(e: Event) {
    e.preventDefault();
    if (cleanTag) choose(step === 'add_tag' ? { add_tag: cleanTag } : { remove_tag: cleanTag });
  }

  async function run() {
    if (busy || !action || !asked) return;
    busy = true;
    error = '';
    stuck = false;
    try {
      await app.runBulk(list, action);
      busy = false;
      close();
    } catch (e) {
      error = (e as Error).message;
      stuck = e instanceof StuckError;
    } finally {
      busy = false;
    }
  }

  /** The arrow keys go through the actions. */
  function moveFocus(by: number) {
    const all = [...dialog.querySelectorAll<HTMLElement>('.actions button')];
    if (!all.length) return;
    const at = all.indexOf(document.activeElement as HTMLElement);
    all[at < 0 ? 0 : (at + by + all.length) % all.length].focus();
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      if (!e.repeat) back();
    } else if (e.key === 'Enter') {
      // A key that is held down must not choose an action and then confirm it.
      if (e.repeat) e.preventDefault();
      // A button with the focus does its own work.
      else if (step === 'confirm' && !(e.target as HTMLElement).closest('button')) {
        e.preventDefault();
        run();
      }
    } else if (step === 'choose' && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      moveFocus(e.key === 'ArrowDown' ? 1 : -1);
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<!-- A click beside the dialog closes it. A drag that starts in the field and ends here is not a click. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && close()}
>
  <div class="dialog" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="bulk-heading">
    <h2 id="bulk-heading">Bulk actions</h2>
    {#if step === 'confirm'}
      {#if asked}
        <p class="question">{question}</p>
      {:else if asked === 0}
        <p role="status">This list has no documents any more.</p>
      {:else if !error}
        <p role="status">Counting the documents…</p>
      {/if}
      {#if error}<div class="err" role="alert">{error}</div>{/if}
      <div class="row">
        <button type="button" class="btn" data-first={asked === 0 || (asked === null && !!error) || undefined} disabled={busy} onclick={back}>Back</button>
        {#if stuck}<button type="button" class="btn" onclick={() => app.showProblems()}>Show</button>{/if}
        {#if asked !== 0}<button type="button" class={['btn', action && 'delete' in action ? 'destroy' : 'primary']} data-first={!!asked || undefined} disabled={busy || !asked} onclick={run}>{busy ? 'One moment…' : verb}</button>{/if}
      </div>
    {:else if step === 'choose'}
      <p role="status">
        {#if error}
          <span class="err">{error}</span>
        {:else if count === null}
          Counting the documents…
        {:else if count === 0}
          This list has no documents.
        {:else if count === 1}
          1 document in this list
        {:else}
          All {documents(count)} in this list
        {/if}
      </p>
      {#if count}
        <div class="actions">
          {#if list.location === 'trash'}
            <button type="button" onclick={() => choose({ restore: true })}><Undo2 size={15} /> Restore all</button>
          {:else}
            {#each places as { to, Icon } (to)}
              <button type="button" onclick={() => choose({ move: to })}><Icon size={15} /> Move to {LOCATION_LABEL[to]}</button>
            {/each}
            <button type="button" onclick={() => askTag('add_tag')}><Tag size={15} /> Add a tag</button>
            <button type="button" onclick={() => askTag('remove_tag')}><Tags size={15} /> Remove a tag</button>
            <button type="button" onclick={() => choose({ seen: true })}><Eye size={15} /> Mark as seen</button>
            <button type="button" onclick={() => choose({ seen: false })}><EyeOff size={15} /> Mark as unseen</button>
            <button type="button" class="danger" onclick={() => choose({ delete: true })}><Trash2 size={15} /> Delete</button>
          {/if}
        </div>
      {/if}
      <div class="row">
        <button type="button" class="btn cancel" onclick={close}>{count === 0 ? 'Close' : 'Cancel'}</button>
      </div>
    {:else}
      <form onsubmit={submitTag}>
        <label>
          <span class="eyebrow">{step === 'add_tag' ? 'Tag to add' : 'Tag to remove'}</span>
          <input class="input" data-first bind:value={tag} list="bulk-tags" maxlength="200" autocomplete="off" autocapitalize="off" spellcheck="false" />
        </label>
        <datalist id="bulk-tags">
          {#each app.tags as t (t.name)}<option value={t.name}></option>{/each}
        </datalist>
        <div class="row">
          <button type="button" class="btn" onclick={back}>Back</button>
          <button class="btn primary" disabled={!cleanTag}>Continue</button>
        </div>
      </form>
    {/if}
  </div>
</div>

<style>
  .dialog {
    width: min(440px, calc(100vw - 40px));
    max-height: 82vh;
    overflow-y: auto;
    padding: 20px;
    display: grid;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  p {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }
  .question {
    color: var(--text);
    font-size: 14.5px;
    overflow-wrap: anywhere;
  }
  .actions {
    display: grid;
    gap: 2px;
    margin: 0 -8px;
  }
  .actions button {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 34px;
    padding: 0 10px;
    border-radius: 8px;
    text-align: left;
    outline: none;
  }
  .actions button :global(svg) {
    color: var(--faint);
    flex: none;
  }
  .actions button:hover,
  .actions button:focus {
    background: var(--accent-soft);
  }
  .actions .danger,
  .actions .danger :global(svg) {
    color: var(--danger);
  }
  form {
    display: grid;
    gap: 14px;
  }
  label {
    display: grid;
    gap: 7px;
  }
  .err {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .destroy {
    background: var(--danger);
    border-color: var(--danger);
    color: var(--danger-ink);
  }
  .destroy:hover:enabled {
    background: var(--danger-hover);
  }
  @media (max-width: 760px) {
    .dialog {
      padding: 16px 14px;
    }
    .actions button {
      height: 40px;
    }
  }
</style>
