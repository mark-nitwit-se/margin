<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { defaultServer } from '../lib/api';
  import AuthCard from './AuthCard.svelte';

  let server = $state(app.server || defaultServer);
</script>

<AuthCard onsubmit={() => app.connect(server)}>
  <p>Connect to your Margin server. Your library stays on the server that you or your host runs.</p>
  <label>
    <span class="eyebrow">Server address or invitation link</span>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="input" bind:value={server} placeholder="https://margin.example.com" autocomplete="url" spellcheck="false" autocapitalize="off" required autofocus />
  </label>
  {#if app.notice && !app.connectError}<div class="notice" role="status">{app.notice}</div>{/if}
  {#if app.connectError}<div class="err" role="alert">{app.connectError}</div>{/if}
  <button class="btn primary" disabled={app.connecting}>{app.connecting ? 'Connecting…' : 'Connect'}</button>
</AuthCard>
