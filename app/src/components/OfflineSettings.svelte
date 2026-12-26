<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { KEEP, sync } from '../lib/sync.svelte';
  import type { Keep } from '../lib/syncrules';
  import { clock, documents, fileSize } from '../lib/util';
  import { worker } from '../lib/worker.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let numbers = $state<{ kept: number; bytes: number | null; persisted: boolean | null } | null>(null);
  let removing = $state(false);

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
    <p>Your library stays on the server. {connection.offline ? 'You are offline, so you cannot read here until the connection is back.' : 'Without the copy, Margin needs a connection on this device.'}</p>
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
  .problem {
    color: var(--danger);
  }
</style>
