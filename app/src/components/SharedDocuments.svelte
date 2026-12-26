<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { app } from '../lib/state.svelte';
  import type { Doc } from '../lib/types';
  import { longDay } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';

  /** How many rows the list has at first, and how many each "Show more" adds. */
  const PAGE = 50;

  /** The documents with a public link: those of the library, the newest first, then those in the Trash. Empty until the answer is here. */
  let docs = $state<Doc[] | null>(null);
  /** The server has more than these. */
  let more = $state(false);
  let loading = $state(false);
  /** How many rows the list may have. */
  let most = PAGE;
  let failed = $state(false);
  let ending = $state<Doc | null>(null);
  let section: HTMLElement;
  /** The links that were turned off here, by document. A copy can still have the row from before. */
  const ended = new Map<string, string>();
  let asked = 0;

  // Again after each change of the library, such as an undo that brings a document back from the Trash.
  $effect(() => {
    app.revision;
    untrack(() => load());
  });

  // The command palette opens Settings at this section.
  $effect(() => {
    if (app.view.kind === 'settings' && app.view.section === 'shares') section.scrollIntoView({ block: 'center' });
  });

  /** Loads the list with up to `rows` rows, from the start: a link can have come or gone. */
  async function load(rows = most) {
    const now = ++asked;
    loading = true;
    try {
      const all: Doc[] = [];
      // Only the list of the Trash has what is there.
      for (const location of [undefined, 'trash']) {
        // One row more than the list shows says if there are more. The server gives 1,000 at a time.
        for (let offset = 0; all.length <= rows; ) {
          const limit = Math.min(1000, rows + 1 - all.length);
          const part = await api.docs({ location, filter: 'shared:true', limit, offset });
          if (now !== asked) return;
          all.push(...part);
          offset += part.length;
          if (part.length < limit) break;
        }
      }
      [most, more, failed] = [rows, all.length > rows, false];
      // A document that moved between two answers comes twice.
      docs = [...new Map(all.slice(0, rows).map((d) => [d.id, d])).values()].filter((d) => ended.get(d.id) !== d.shared_at);
    } catch (e) {
      if (now !== asked) return;
      // Offline without a copy, or a server from before there were links.
      failed = !docs;
      if (rows > most) app.error(e);
    } finally {
      if (now === asked) loading = false;
    }
  }

  async function turnOff() {
    const { id, shared_at } = ending!;
    await app.unshare(ending!);
    ended.set(id, shared_at!);
    docs = docs?.filter((d) => d.id !== id) ?? null;
    app.toast('Link turned off');
  }
</script>

<section bind:this={section}>
  <div class="eyebrow">Shared documents</div>
  <p>Anyone with the link of one of these documents can read your highlights, notes and tags of it. To share a document, open it and choose “Share highlights” in its Info panel.</p>
  {#if failed}
    <p role="status">The list could not be loaded.</p>
  {:else if docs?.length}
    <ul>
      {#each docs as doc (doc.id)}
        <li>
          <div class="about">
            <b>{doc.title}</b>
            <span>Link made on {longDay(doc.shared_at!)}{doc.deleted_at ? ' · in the Trash, so the link does not work now' : ''}</span>
          </div>
          <button class="btn" aria-label={`Turn off the link of ${doc.title}`} onclick={() => connection.mayChange() && (ending = doc)}>Turn off</button>
        </li>
      {/each}
    </ul>
    {#if more}<button class="btn more" disabled={loading} onclick={() => load(most + PAGE)}>Show more</button>{/if}
  {:else if docs}
    <p role="status">No document has a link.</p>
  {/if}
</section>

{#if ending}
  <ConfirmDialog title="Turn off the link" action="Turn off" danger onconfirm={turnOff} onclose={() => (ending = null)}>
    <p>The link of <b>{ending.title}</b> stops working for everyone who has it. You can make another one later, but not the same.</p>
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
  .more {
    justify-self: start;
    margin-top: 10px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 52px;
    padding: 8px 14px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .about {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    overflow-wrap: anywhere;
  }
  .about span {
    font-size: 12px;
    color: var(--muted);
  }
</style>
