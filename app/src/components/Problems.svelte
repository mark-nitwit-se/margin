<script lang="ts">
  import { onMount } from 'svelte';
  import { copy } from '../lib/copy';
  import { count } from '../lib/drafts';
  import { app } from '../lib/state.svelte';
  import { sync } from '../lib/sync.svelte';
  import { describe, type Problem } from '../lib/queue';
  import { copyText } from '../lib/util';

  /**
   * What the server refused of the changes that waited, and what does not get through. A text that is lost is here for the last
   * time, so the user can take it along.
   */

  const waiting = $derived(sync.changes + copy.drafts.size);

  let close: HTMLButtonElement;
  onMount(() => close.focus());

  async function clear() {
    // Only what the user saw. Another one can come in while the list is open.
    await copy.forgetProblems(new Set(sync.problems.map((p) => p.id)));
    if (!sync.stuck.length) app.problemsOpen = false;
  }

  async function take(text: string) {
    if (await copyText(text)) app.toast('Copied');
    else app.toast('Margin could not copy the text.', 'error');
  }
</script>

<!-- Escape keeps the list, because it is the only place with these texts. -->
<svelte:window onkeydown={(e) => e.key === 'Escape' && (app.problemsOpen = false)} />

{#snippet lost(text: string)}
  <blockquote>{text}</blockquote>
  <button class="link" onclick={() => take(text)}>Copy</button>
{/snippet}

{#snippet details(p: Omit<Problem, 'id'>)}
  {#if p.quote}{@render lost(p.quote)}{/if}
  {#if p.note}{#if p.quote}<p>Its note:</p>{/if}{@render lost(p.note)}{/if}
  {#each p.values ?? [] as [name, value] (name)}
    {#if value.length > 60}
      <p>{name}:</p>
      {@render lost(value)}
    {:else}
      <p class="value">{name}: <b>{value}</b></p>
    {/if}
  {/each}
{/snippet}

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={(e) => e.target === e.currentTarget && (app.problemsOpen = false)}>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="problems-heading">
    <h2 id="problems-heading">Changes that were not saved</h2>
    <div class="all">
      {#if waiting && sync.trouble}
        <p>The sync does not work, so {count(waiting, 'change')} {waiting === 1 ? 'waits' : 'wait'} on this device and the lists can be old. Margin goes on trying. The last error: {sync.trouble}</p>
      {/if}
      {#if sync.stuck.length}
        <p>These do not get through, although the server answers. Margin goes on trying.</p>
        <ul>
          {#each sync.stuck as e (e.id)}
            <li>
              <p>{describe(e).text}. {e.failed?.why}</p>
              {@render details(describe(e))}
              <button class="link" onclick={() => sync.giveUp(e.id)}>Discard this change</button>
            </li>
          {/each}
        </ul>
      {/if}
      {#if sync.problems.length}
        {#if sync.stuck.length}<p>These are not on the server:</p>{/if}
        <ul>
          {#each sync.problems as p (p.id)}
            <li>
              <p>{p.text}</p>
              {@render details(p)}
            </li>
          {/each}
        </ul>
      {/if}
      {#if !sync.stuck.length && !sync.problems.length && !(waiting && sync.trouble)}<p>There is nothing in the list.</p>{/if}
    </div>
    <div class="row">
      {#if sync.stuck.length || sync.trouble}<button class="btn" onclick={() => sync.now()}>Try again now</button>{/if}
      {#if sync.problems.length}<button class="btn" onclick={clear}>Clear the list</button>{/if}
      <button class="btn primary" bind:this={close} onclick={() => (app.problemsOpen = false)}>Close</button>
    </div>
  </div>
</div>

<style>
  .dialog {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr) auto;
    gap: 14px;
    width: min(520px, calc(100vw - 40px));
    max-height: 80vh;
    padding: 20px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  .all {
    display: grid;
    gap: 16px;
    overflow-y: auto;
  }
  ul {
    display: grid;
    gap: 16px;
    min-width: 0;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .value {
    margin-top: 4px;
  }
  b {
    color: var(--text);
    font-weight: 600;
  }
  p {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  li p:not(:first-child) {
    margin-top: 6px;
  }
  blockquote {
    margin: 6px 0 4px;
    padding-left: 10px;
    border-left: 2px solid var(--border-strong);
    font-family: var(--serif);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
  .link {
    margin-right: 12px;
    color: var(--accent);
    font-weight: 600;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
  }
  @media (max-width: 760px), (pointer: coarse) {
    .link {
      min-width: 40px;
      min-height: 40px;
      text-align: left;
    }
  }
</style>
