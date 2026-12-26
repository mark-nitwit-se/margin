<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { ACTIONS, assignKeys, isDefault, isPaletteKey, keySigns, readNewKey, resetAll, SCOPES, scopeOf, usedBy, type Action } from '../lib/shortcuts';
  import { FIND_KEY, focusAfterKey, PALETTE_KEY } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';

  /** The row that changes. Without `wanted` it waits for a key press. With it, other actions have the keys, and the user has to say yes. */
  let edit = $state.raw<{ action: Action; wanted?: readonly string[]; problem?: string } | null>(null);
  const waiting = $derived(edit && !edit.wanted ? edit : null);
  const asking = $derived(edit?.wanted ? { action: edit.action, wanted: edit.wanted } : null);
  let resettingAll = $state(false);
  let list: HTMLElement;
  /** The key that ended the wait can still be down. Its repeats must not start an action. */
  let held = false;

  const anyChanged = $derived(ACTIONS.some((a) => !isDefault(app.keys, a)));

  const scopeName = (action: Action) => SCOPES.find((s) => s.id === scopeOf(action))!.name.toLowerCase();
  /** The name of an action for a row. Lists and the reader have actions with the same label. */
  const nameFor = (action: Action, row: Action) => (scopeOf(action) === scopeOf(row) ? action.label : `${action.label} (${scopeName(action)})`);
  const rowButton = (action: Action, name: string) => list.querySelector<HTMLElement>(`[data-action="${action.id}"] .${name}`);

  function give(action: Action, wanted: readonly string[]) {
    app.setShortcuts(assignKeys(app.settings.shortcuts, action, wanted));
    edit = null;
  }

  /** Gives the keys to the action, or asks first if others have them. */
  function choose(action: Action, wanted: readonly string[]) {
    if (!usedBy(app.keys, action, wanted).length) return give(action, wanted);
    edit = { action, wanted };
    setTimeout(() => rowButton(action, 'replace')?.focus());
  }

  async function resetEverything() {
    app.setShortcuts(resetAll(app.settings.shortcuts));
    // After the dialog is gone. The button that opened it is disabled now.
    setTimeout(() => list.querySelector<HTMLElement>('.change')?.focus());
  }

  // This runs before all other key handlers, so the key does not also do what it did until now.
  function onKey(e: KeyboardEvent) {
    // The focus moves after a button was pressed, so an Enter key that is still down would press the next one.
    if (e.repeat && (held || e.key === 'Enter')) {
      e.stopImmediatePropagation();
      e.preventDefault();
      return;
    }
    held = false;
    if (!edit) return;
    e.stopImmediatePropagation();
    // The keys that move the focus and press a button do that here too. A press on another button ends the change.
    if (e.key === 'Tab' || ((e.key === 'Enter' || e.key === ' ') && (e.target as HTMLElement).closest?.('button'))) return;
    // Other combinations, such as a reload, stay with the browser.
    if (!(e.metaKey || e.ctrlKey || e.altKey) || isPaletteKey(e)) e.preventDefault();
    if (e.repeat) return;
    const { action } = edit;
    const read = readNewKey(e);
    if (!read) return;
    held = true;
    const asked = !!asking;
    if (read === 'cancel') edit = null;
    else if ('problem' in read) {
      // The question stays until it has an answer.
      if (waiting) edit = { action, problem: read.problem };
    } else if (waiting || read.keys.length) choose(action, read.keys);
    // "Replace" had the focus, and it is gone.
    if (asked && !edit) setTimeout(() => rowButton(action, 'change')?.focus());
  }

  /** A click anywhere else ends the change, also one that opens a dialog or puts the cursor in a field. */
  function onClick(e: MouseEvent) {
    if (edit && !(e.target as HTMLElement).closest?.(`[data-action="${edit.action.id}"]`)) edit = null;
  }
</script>

<svelte:window onkeydowncapture={onKey} onclickcapture={onClick} />

<div bind:this={list}>
  <section>
    <p>
      Choose “Change” and press the new key: a letter, a number or a sign. Escape stops, and Backspace leaves the action without a key. The arrow keys, Enter,
      Escape, Backspace, {PALETTE_KEY} and {FIND_KEY} cannot be changed.
    </p>
    <div><button class="btn" disabled={!anyChanged} onclick={() => (resettingAll = true)}>Reset all</button></div>
  </section>

  {#each SCOPES as scope (scope.id)}
    <section>
      <div class="eyebrow" id="keys-{scope.id}">{scope.name}</div>
      <ul aria-labelledby="keys-{scope.id}">
        {#each ACTIONS.filter((a) => scopeOf(a) === scope.id) as action (action.id)}
          {@render row(action)}
        {/each}
      </ul>
    </section>
  {/each}
</div>

{#snippet row(action: Action)}
  <li data-action={action.id}>
    <span class="label">{action.label}</span>
    <span class="say" role="status">
      {#if asking?.action === action}
        Used by {usedBy(app.keys, action, asking.wanted).map((a) => nameFor(a, action)).join(' and ')}
      {:else if waiting?.action === action}
        {waiting.problem ?? 'Press a key'}
      {/if}
    </span>
    {#if asking?.action === action}
      <button
        class="btn replace"
        onclick={(e) => {
          if (asking) give(action, asking.wanted);
          focusAfterKey(e, () => rowButton(action, 'change'));
        }}>Replace</button
      >
    {:else if waiting?.action !== action}
      <span class="keys">
        {#each keySigns(app.keys, action) as sign (sign)}<kbd>{sign}</kbd>{:else}<span class="none">No key</span>{/each}
      </span>
      {#if !isDefault(app.keys, action)}
        <button
          class="btn"
          aria-label="Reset the key of {action.label} ({scopeName(action)})"
          onclick={(e) => {
            choose(action, action.keys);
            if (!edit) focusAfterKey(e, () => rowButton(action, 'change'));
          }}>Reset</button
        >
      {/if}
    {/if}
    <button
      class="btn change"
      aria-label={edit?.action === action ? undefined : `Change the key of ${action.label} (${scopeName(action)})`}
      onclick={(e) => {
        const button = e.currentTarget;
        edit = edit?.action === action ? null : { action };
        focusAfterKey(e, () => button);
      }}>{edit?.action === action ? 'Cancel' : 'Change'}</button
    >
  </li>
{/snippet}

{#if resettingAll}
  <ConfirmDialog title="Reset all shortcuts" action="Reset all" onconfirm={resetEverything} onclose={() => (resettingAll = false)}>
    <p>Every action gets its default key again.</p>
  </ConfirmDialog>
{/if}

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 44px;
    padding: 6px 8px 6px 14px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .say {
    flex: 1;
    text-align: right;
    font-size: 12.5px;
    color: var(--accent);
  }
  .keys {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-right: 6px;
  }
  .none {
    font-size: 12px;
    color: var(--faint);
  }
  @media (max-width: 760px) {
    li {
      flex-wrap: wrap;
      justify-content: flex-end;
      padding: 8px 8px 8px 12px;
    }
    .label {
      flex: 1 1 130px;
    }
  }
</style>
