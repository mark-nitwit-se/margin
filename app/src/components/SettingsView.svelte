<script lang="ts">
  import { app, MODES } from '../lib/state.svelte';
  import type { LibraryMode } from '../lib/types';
</script>

<div class="view card">
  <header>
    <h1>Settings</h1>
  </header>
  <div class="body">
    <section>
      <div class="eyebrow">Library configuration</div>
      <p>Each document is in one location. Choose the flow that fits how you read. Margin moves your documents when you change this.</p>
      <div class="modes">
        {#each Object.keys(MODES) as LibraryMode[] as m}
          <button class:on={app.settings.libraryMode === m} onclick={() => app.setLibraryMode(m)}>
            <b>{MODES[m].label}</b>
            <span>{MODES[m].blurb}</span>
          </button>
        {/each}
      </div>
    </section>

    <section>
      <div class="eyebrow">After you move a document in the reading view</div>
      <div class="modes two">
        <button class:on={app.settings.afterMove === 'next'} onclick={() => app.updateSettings({ afterMove: 'next' })}>
          <b>Open the next document</b><span>Continue through the list</span>
        </button>
        <button class:on={app.settings.afterMove === 'list'} onclick={() => app.updateSettings({ afterMove: 'list' })}>
          <b>Go back to the list</b><span>Choose the next document yourself</span>
        </button>
      </div>
    </section>

    <section>
      <div class="eyebrow">Highlighting</div>
      <label class="toggle">
        <input type="checkbox" checked={app.settings.autoHighlight} onchange={(e) => app.updateSettings({ autoHighlight: e.currentTarget.checked })} />
        Highlight text as soon as you select it
      </label>
    </section>

    <section>
      <div class="eyebrow">Import</div>
      <p>Bring your saved links and feeds from Pocket, Instapaper, Raindrop.io, Readwise Reader, a feed reader or a CSV file.</p>
      <div><button class="btn" onclick={() => app.openImport()}>Import from another app</button></div>
    </section>

    <section>
      <div class="eyebrow">Server</div>
      <div class="server">
        <code>{app.server}</code>
        <button class="btn" onclick={() => app.disconnect()}>Disconnect</button>
      </div>
    </section>
  </div>
</div>

<style>
  .view {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  header {
    padding: 16px 22px 12px;
    border-bottom: 1px solid var(--border);
  }
  h1 {
    margin: 0;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
  }
  .body {
    flex: 1;
    overflow-y: auto;
    padding: 6px 22px 30px;
    max-width: 760px;
  }
  section {
    padding: 18px 0;
    border-bottom: 1px solid var(--border);
    display: grid;
    gap: 10px;
  }
  p {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
  }
  .modes {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 8px;
  }
  .modes.two {
    grid-template-columns: repeat(2, 1fr);
  }
  .modes button {
    display: grid;
    gap: 3px;
    padding: 12px 14px;
    text-align: left;
    border-radius: 10px;
    border: 1px solid var(--border-strong);
    background: rgba(4, 9, 16, 0.35);
  }
  .modes button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .modes span {
    font-size: 12px;
    color: var(--muted);
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .toggle input {
    accent-color: var(--accent);
  }
  .server {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  code {
    font-family: var(--mono);
    color: var(--muted);
  }
</style>
