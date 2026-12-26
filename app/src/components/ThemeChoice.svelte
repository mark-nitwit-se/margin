<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { THEMES } from '../lib/theme';
  import type { Theme } from '../lib/types';
</script>

<!-- One row, narrow enough for the popover of the reader. -->
<div class="theme-choice" role="group" aria-label="Theme">
  {#each Object.entries(THEMES) as [theme, label] (theme)}
    <button class={{ on: app.settings.theme === theme }} aria-pressed={app.settings.theme === theme} onclick={() => app.updateSettings({ theme: theme as Theme })}>{label}</button>
  {/each}
</div>

<style>
  .theme-choice {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: auto;
    padding: 2px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
  }
  button {
    height: 26px;
    padding: 0 6px;
    border-radius: 6px;
    color: var(--muted);
    font-size: 12.5px;
    font-weight: 600;
  }
  button:hover {
    color: var(--text);
  }
  button.on {
    background: var(--accent);
    color: var(--accent-ink);
  }
</style>
