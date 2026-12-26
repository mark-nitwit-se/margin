<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { copy } from '../lib/copy';
  import { count } from '../lib/drafts';
  import { app } from '../lib/state.svelte';
  import type { Files } from '../lib/files';
  import { FILES, KEEP, LIMITS, sync, type Numbers } from '../lib/sync.svelte';
  import type { Keep } from '../lib/syncrules';
  import { clock, documents, fileSize } from '../lib/util';
  import { worker } from '../lib/worker.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let numbers = $state.raw<Numbers | null>(null);
  let removing = $state(false);
  let discarding = $state(false);
  const waiting = $derived(sync.changes + copy.drafts.size);

  // While the texts and the files come in, the numbers grow.
  $effect(() => {
    void [sync.at, sync.keep, sync.files, sync.limit, sync.filesFull];
    if (!sync.ready) return;
    const look = (files: boolean) => sync.numbers(files).then((n) => (numbers = files ? n : { ...n, files: numbers?.files ?? null }), () => {});
    // The rest does not wait for the numbers of the files.
    look(false).then(() => look(true));
    const { filling, copying } = sync;
    if (!filling && !copying) return;
    // The files have no new numbers while only texts come in.
    const timer = setInterval(() => look(copying), 2000);
    return () => clearInterval(timer);
  });

  /** Why some files are not here, or nothing. */
  const missing = $derived.by(() => {
    const files = numbers?.files;
    if (!files || files.have === files.total) return '';
    const failed = Math.min(sync.filesFailed, files.total - files.have - files.left - files.large);
    const late = files.total - files.have - files.left - files.large - failed;
    return [
      files.left && `${count(files.left, 'file')} ${files.left === 1 ? 'does' : 'do'} not fit in the limit. The files of the documents that you opened or saved last come first.`,
      files.large && `${count(files.large, 'file')} ${files.large === 1 ? 'is' : 'are'} too large to keep.`,
      failed && `${count(failed, 'file')} could not be fetched. Sync now tries again.`,
      late && !sync.filesFull && (sync.copying ? 'More are coming.' : `${count(late, 'file')} ${late === 1 ? 'has' : 'have'} not come yet.`),
    ]
      .filter(Boolean)
      .join(' ');
  });

  /** What this device keeps, in words. */
  const kept = $derived.by(() => {
    const texts = { lists: 'the text of all documents in Inbox, Later and Shortlist', library: 'the text of your whole library', nothing: '' }[sync.keep];
    const limit = sync.limit ? ` up to ${LIMITS.find(([bytes]) => bytes === sync.limit)?.[1]}` : '';
    const files = { all: `, with their PDFs and images${limit}`, images: `, with their images${limit}`, none: '' }[sync.files];
    const pdfs = sync.files === 'all' ? '' : ' Of a PDF it keeps the text view, but not the pages.';
    return `Margin keeps ${texts ? `${texts}, and ` : ''}the text of each document that you open here${files}.${pdfs} The texts of PDFs take at most 100 MB together, and the newest ones stay.`;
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
    </p>
    <label>
      <span>Keep for reading offline</span>
      <select class="input" value={sync.keep} onchange={(e) => sync.setKeep(e.currentTarget.value as Keep)}>
        {#each Object.entries(KEEP) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
    <label>
      <span>Files</span>
      <select class="input" value={sync.files} onchange={(e) => sync.setFiles(e.currentTarget.value as Files)}>
        {#each Object.entries(FILES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    </label>
    {#if sync.files !== 'none'}
      <label>
        <span>Space for files</span>
        <select class="input" value={sync.limit} onchange={(e) => sync.setFiles(sync.files, Number(e.currentTarget.value))}>
          {#each LIMITS as [bytes, label] (bytes)}<option value={bytes}>{label}</option>{/each}
        </select>
      </label>
    {/if}
    <p>{kept} This is for this device only.</p>
    <p role="status">
      {status}.
      {#if numbers}
        The text of {documents(numbers.texts)} is on this device ({fileSize(numbers.textBytes)}){sync.filling ? ', and more is coming' : ''}.
      {/if}
    </p>
    {#if numbers && !numbers.files && sync.files !== 'none'}
      <p>Files on this device: …</p>
    {:else if numbers?.files?.total}
      <p role="status">{numbers.files.have.toLocaleString()} of {count(numbers.files.total, 'file')} {numbers.files.total === 1 ? 'is' : 'are'} on this device ({fileSize(numbers.files.bytes)}). {missing}</p>
    {/if}
    {#if numbers?.free}<p>This browser has about {fileSize(numbers.free)} free for Margin.</p>{/if}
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
    {#if sync.filesFull && !sync.full}
      <p class="problem" role="status">There is no space left for more files. Free some space and press Sync now, or choose a lower limit.</p>
    {/if}
    {#if sync.full}
      <p class="problem" role="status">There is no space left for more. Choose less above, or free some space and press Sync now.</p>
    {:else if numbers?.texts && numbers.persisted !== null}
      <p>{numbers.persisted ? 'The browser agreed to keep the copy.' : 'The browser can delete the copy when space gets short. Margin then gets it again.'}</p>
    {/if}
    {#if worker.insecure}<p>Without a connection, this page cannot start again after you close it. For that, the address of your server must start with https.</p>{/if}
    <div class="row">
      <button class="btn" disabled={sync.running || connection.offline} onclick={() => sync.now()}>Sync now</button>
      {#if numbers?.files?.have}<button class="btn" onclick={() => sync.setFiles('none')}>Remove the files</button>{/if}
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
