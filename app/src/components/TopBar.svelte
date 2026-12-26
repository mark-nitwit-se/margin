<script lang="ts">
  import { app } from '../lib/state.svelte';
  import StatusLine from './StatusLine.svelte';
  import { Menu, Plus, Search } from '@lucide/svelte';
</script>

<!-- The bar above each screen in the phone layout. The reader has a bar of its own. -->
<div class="top-bar">
  <button class="icon-btn menu" aria-label="Menu" aria-expanded={app.menuOpen} onclick={() => (app.menuOpen = true)}><Menu size={20} /></button>
  <div class="name">
    <h1>{app.title}</h1>
    <StatusLine />
  </div>
  <button class="icon-btn" aria-label="Search" onclick={() => (app.paletteOpen = true)}><Search size={19} /></button>
  <button class="icon-btn" aria-label="Add a link" onclick={() => (app.addOpen = true)}><Plus size={21} /></button>
</div>

<style>
  .top-bar {
    display: flex;
    align-items: center;
    gap: 4px;
    flex: none;
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    background: var(--panel);
  }
  /* The line under the title fits in the height of the buttons, so the bar stays as it is. */
  .name {
    flex: 1;
    min-width: 0;
    margin: 0 4px;
  }
  h1 {
    margin: 0;
    line-height: 1.25;
    font-size: 17px;
    font-weight: 720;
    letter-spacing: -0.01em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .icon-btn {
    color: var(--text);
  }
</style>
