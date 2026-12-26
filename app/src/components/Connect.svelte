<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { defaultServer } from '../lib/api';
  import { BookOpenText } from '@lucide/svelte';

  let server = $state(app.server || defaultServer);
  let token = $state(app.token);
</script>

<div class="wrap">
  <form
    class="card"
    onsubmit={(e) => {
      e.preventDefault();
      app.connect(server.trim(), token.trim());
    }}
  >
    <div class="logo"><BookOpenText size={22} /> Margin</div>
    <p>Connect to your Margin server. Your library stays on the server that you run.</p>
    <label>
      <span class="eyebrow">Server address</span>
      <input class="input" bind:value={server} placeholder="https://margin.example.com" spellcheck="false" autocapitalize="off" />
    </label>
    <label>
      <span class="eyebrow">Access token</span>
      <input class="input" type="password" bind:value={token} placeholder="Leave empty if the server has no token" />
    </label>
    {#if app.connectError}<div class="err">{app.connectError}</div>{/if}
    <button class="btn primary" disabled={app.connecting}>{app.connecting ? 'Connecting…' : 'Connect'}</button>
  </form>
</div>

<style>
  .wrap {
    height: 100%;
    display: grid;
    place-items: center;
  }
  form {
    width: 380px;
    padding: 28px;
    display: grid;
    gap: 16px;
  }
  .logo {
    display: flex;
    align-items: center;
    gap: 9px;
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.02em;
  }
  .logo :global(svg) {
    color: var(--accent);
  }
  p {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }
  label {
    display: grid;
    gap: 6px;
  }
  .err {
    color: var(--danger);
  }
  .btn {
    justify-content: center;
    height: 36px;
  }
</style>
