<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { copy } from '../lib/copy';
  import { count } from '../lib/drafts';
  import { app } from '../lib/state.svelte';
  import { KEEP, sync } from '../lib/sync.svelte';
  import type { Keep } from '../lib/syncrules';
  import { clock, documents, fileSize } from '../lib/util';
  import { worker } from '../lib/worker.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let numbers = $state<{ kept: number; bytes: number | null; persisted: boolean | null } | null>(null);
  let removing = $state(false);
  let discarding = $state(false);
  const waiting = $derived(sync.changes + copy.drafts.size);

  // While the texts come in, the numbers grow.
  $effect(() => {
    void sync.at;
    void sync.keep;
    if (!sync.ready) return;
    const look = () => sync.numbers().then((n) => (numbers = n), () => {});
    look();
    if (!sync.filling) return;
    const timer = setInterval(look, 2000);
    return () => clearInterval(timer);
  });

  const status = $derived(
    sync.failed && !connection.offline ? `The last sync did not work. ${sync.failed}` : sync.at ? `${connection.offline ? 'Offline · synced' : 'Synced'} ${clock(sync.at)}` : connection.offline ? 'Offline' : 'The first sync is running',
  );
</script>

<section>
  <div class="eyebrow">Offline</div>
  {#if sync.problem}
    <p role="status">This device keeps no copy of your library, so Margin needs a connection. {sync.problem}</p>
    {#if sync.off}<div><button class="btn" onclick={() => sync.turnOn()}>Keep a copy on this device</button></div>{/if}
  {:else}
    <p>
      Margin keeps a copy of your library on this device, so that you can read without a connection. The copy is not encrypted. It is deleted when you sign out.
      Images and PDFs are not in it.
    </p>
    <label>
      <span>Keep for reading offline</span>
      <select class="input" value={sync.keep} onchange={(e) => sync.setKeep(e.currentTarget.value as Keep)}>
        {#each Object.entries(KEEP) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
    <p>This is for this device only. Documents that you open here are always kept.</p>
    <p role="status">
      {status}.
      {#if numbers}
        The text of {documents(numbers.kept)} is on this device{sync.filling ? ', and more is coming' : ''}.
        {#if numbers.bytes}Margin uses about {fileSize(numbers.bytes)} here.{/if}
      {/if}
    </p>
    {#if waiting}
      <div class="row waiting">
        <p role="status">{count(waiting, 'change')} {waiting === 1 ? 'waits' : 'wait'} on this device{connection.offline ? ' until you are online again' : ''}.</p>
        <button class="btn" onclick={() => (discarding = true)}>Discard changes</button>
      </div>
    {/if}
    {#if sync.problems.length || sync.stuck.length}
      <div class="row waiting">
        <p role="status">{[sync.stuck.length && `${count(sync.stuck.length, 'change')} not sent, although the server answers.`, sync.problems.length && `${count(sync.problems.length, 'change')} could not be saved.`].filter(Boolean).join(' ')}</p>
        <button class="btn" onclick={() => (app.problemsOpen = true)}>Show</button>
      </div>
    {/if}
    {#if sync.full}
      <p class="problem" role="status">There is no space left for more. Choose less above, or free some space and press Sync now.</p>
    {:else if numbers?.kept && numbers.persisted !== null}
      <p>{numbers.persisted ? 'The browser agreed to keep the copy.' : 'The browser can delete the copy when space gets short. Margin then gets it again.'}</p>
    {/if}
    {#if worker.insecure}<p>Without a connection, this page cannot start again after you close it. For that, the address of your server must start with https.</p>{/if}
    <div class="row">
      <button class="btn" disabled={sync.running || connection.offline} onclick={() => sync.now()}>Sync now</button>
      <button class="btn" onclick={() => (removing = true)}>Remove the copy from this device</button>
    </div>
  {/if}
</section>

{#if removing}
  <ConfirmDialog title="Remove the copy from this device" action="Remove" danger onconfirm={() => sync.remove()} onclose={() => (removing = false)}>
    {#if waiting}<p>{count(waiting, 'change')} {waiting === 1 ? 'has' : 'have'} not reached the server. {waiting === 1 ? 'It is' : 'They are'} lost with the copy, except your notes.</p>{/if}
    {#if sync.problems.length}<p>The list of {count(sync.problems.length, 'change')} that could not be saved goes too, with the texts in it.</p>{/if}
    <p>Your library stays on the server. {connection.offline ? 'You are offline, so you cannot read here until the connection is back.' : 'Without the copy, Margin needs a connection on this device.'}</p>
  </ConfirmDialog>
{/if}

{#if discarding}
  <ConfirmDialog title="Discard changes" action="Discard" danger onconfirm={() => sync.discard()} onclose={() => (discarding = false)}>
    <p>{count(waiting, 'change')} {waiting === 1 ? 'is' : 'are'} only on this device: what you moved, tagged, highlighted or wrote without a connection. You cannot undo this.</p>
  </ConfirmDialog>
{/if}

<style>
  label {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
  }
  select {
    width: auto;
    max-width: 100%;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .waiting {
    align-items: center;
    gap: 8px 12px;
  }
  .problem {
    color: var(--danger);
  }
</style>
