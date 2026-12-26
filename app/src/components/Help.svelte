<script lang="ts">
  import { ACTIONS, keySigns, SCOPES, scopeOf, type Scope } from '../lib/shortcuts';
  import { app } from '../lib/state.svelte';
  import { FIND_KEY, PRINT_KEY } from '../lib/util';
  import { phone } from '../lib/layout.svelte';
  import { X } from '@lucide/svelte';

  /** What is not a single key of an action. */
  const others: Record<Scope, [string, string][]> = {
    everywhere: [['⌘K', 'Command palette'], ['Esc', 'End Edit Home (start it on Home or with ⌘K)']],
    lists: [],
    review: [],
    reading: [[FIND_KEY, 'Find in document (again: find of the browser)'], [PRINT_KEY, 'Print the document'], ['⌥ drag', 'Select without a highlight'], ['⇧→ / ⇧←', 'Move the end of the open highlight by a word'], ['⌥⇧→ / ⌥⇧←', 'Move the beginning of the open highlight by a word'], ['Esc', 'Right after such a move, or while a handle moves: put the highlight back as it was']],
  };

  const COLUMNS: Scope[][] = [['everywhere', 'review'], ['lists'], ['reading']];
  const nameOf = (scope: Scope) => SCOPES.find((s) => s.id === scope)!.name;

  const keysIn = (scope: Scope): [string, string][] => [
    ...ACTIONS.filter((a) => scopeOf(a) === scope).map((a): [string, string] => [keySigns(app.keys, a).join(' / '), a.label]),
    ...others[scope],
  ];

  function openSettings() {
    app.helpOpen = false;
    app.navigate({ kind: 'settings', tab: 'keyboard' });
  }
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (app.helpOpen = false)} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={(e) => e.target === e.currentTarget && (app.helpOpen = false)}>
  <div class="dialog">
    {#if phone.current}<button class="icon-btn close" aria-label="Close" onclick={() => (app.helpOpen = false)}><X size={18} /></button>{/if}
    <h2>Keyboard shortcuts</h2>
    <div class="cols">
      {#each COLUMNS as scopes (scopes[0])}
        <div>
          {#each scopes as scope (scope)}
            <div class="part">
              <div class="eyebrow">{nameOf(scope)}</div>
              {#each keysIn(scope) as [keys, label] (label)}
                <div class="row"><span>{label}</span>{#if keys}<kbd>{keys}</kbd>{:else}<span class="none">No key</span>{/if}</div>
              {/each}
            </div>
          {/each}
        </div>
      {/each}
    </div>
    <p>You can change the keys in <button onclick={openSettings}>Settings</button>.</p>
  </div>
</div>

<style>
  .overlay {
    padding-top: 9vh;
  }
  .dialog {
    width: min(860px, calc(100vw - 40px));
    padding: 22px;
    max-height: 82vh;
    overflow-y: auto;
  }
  h2 {
    margin: 0 0 14px;
    font-size: 17px;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 26px;
  }
  .eyebrow {
    margin-bottom: 8px;
  }
  .part + .part {
    margin-top: 22px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    padding: 5px 0;
    color: var(--nav);
  }
  kbd {
    flex: none;
    white-space: nowrap;
  }
  .none {
    font-size: 12px;
    color: var(--faint);
  }
  p {
    margin: 16px 0 0;
    color: var(--muted);
  }
  p button {
    color: var(--accent);
    font-weight: 600;
  }
  .close {
    float: right;
    margin: -8px -8px 0 0;
  }
  @media (max-width: 760px) {
    .dialog {
      padding: 18px 14px;
    }
    .cols {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
