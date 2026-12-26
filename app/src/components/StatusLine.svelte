<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { copy } from '../lib/copy';
  import { count } from '../lib/drafts';
  import { app } from '../lib/state.svelte';
  import { sync } from '../lib/sync.svelte';
  import { clock } from '../lib/util';
  import { worker } from '../lib/worker.svelte';
  import { CloudOff } from '@lucide/svelte';

  const waiting = $derived(sync.changes + copy.drafts.size);
</script>

<!-- Says that there is no connection, what waits for it, what does not get through, what the server refused, or that a new version of the app is here. Nothing most of the time. -->
{#if connection.stranger}
  <!-- Such as the login page of a proxy, which a new load of the page shows. -->
  <span class="line" role="status"><CloudOff size={13} /> <span title="Something else answers in place of the server, such as the sign-in page of a proxy">Server not reached</span> <button onclick={() => location.reload()}>Reload</button></span>
{:else if connection.offline}
  <span class="line" role="status"><CloudOff size={13} /> <span>Offline{waiting ? ` · ${count(waiting, 'change')} ${waiting === 1 ? 'waits' : 'wait'}` : sync.at ? ` · synced ${clock(sync.at)}` : ''}</span></span>
{:else if sync.stuck.length}
  <span class="line" role="status"><span>{count(sync.stuck.length, 'change')} not sent</span> <button onclick={() => (app.problemsOpen = true)}>Show</button></span>
{:else if waiting && sync.trouble}
  <!-- The list behind the button says more. -->
  <span class="line" role="status"><span title={sync.trouble}>Sync fails · {waiting} {waiting === 1 ? 'waits' : 'wait'}</span> <button onclick={() => app.showProblems()}>Why</button></span>
{:else if sync.changes}
  <span class="line" role="status"><span>Sending {count(sync.changes, 'change')}</span></span>
{:else if sync.problems.length}
  <span class="line" role="status"><span>{count(sync.problems.length, 'change')} not saved</span> <button onclick={() => (app.problemsOpen = true)}>Show</button></span>
{:else if worker.updateReady}
  <span class="line" role="status"><span>A new version is ready</span> <button onclick={() => worker.reload()}>Reload</button></span>
{/if}

<style>
  .line {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    color: var(--muted);
    font-size: 12px;
    font-weight: 500;
    letter-spacing: 0;
    white-space: nowrap;
  }
  .line span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .line :global(svg) {
    flex: none;
  }
  button {
    color: var(--accent);
    font-weight: 650;
  }
</style>
