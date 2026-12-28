<script lang="ts">
  import { app, MODES, MOST_REVIEWS } from '../lib/state.svelte';
  import type { LibraryMode, SettingsTab } from '../lib/types';
  import AccountSettings from './AccountSettings.svelte';
  import ExportSettings from './ExportSettings.svelte';
  import ImageCopies from './ImageCopies.svelte';
  import NotebookTemplate from './NotebookTemplate.svelte';
  import KeyboardSettings from './KeyboardSettings.svelte';
  import OfflineSettings from './OfflineSettings.svelte';
  import PeopleSettings from './PeopleSettings.svelte';
  import SharedDocuments from './SharedDocuments.svelte';
  import ThemeChoice from './ThemeChoice.svelte';

  const tabs = $derived<[SettingsTab, string][]>([['general', 'General'], ['keyboard', 'Keyboard'], ['account', 'Account'], ...(app.isAdmin ? ([['people', 'People']] as [SettingsTab, string][]) : [])]);
  const tab = $derived((app.view.kind === 'settings' && tabs.find(([id]) => app.view.kind === 'settings' && id === app.view.tab)?.[0]) || 'general');
</script>

<div class="view card">
  <header>
    <h1 class="screen-title">Settings</h1>
    <nav class="scroll-x">
      {#each tabs as [id, label] (id)}
        <button class={{ on: tab === id }} aria-current={tab === id ? 'page' : undefined} onclick={() => (app.view = { kind: 'settings', tab: id })}>{label}</button>
      {/each}
    </nav>
  </header>
  <div class="body">
    {#if tab === 'keyboard'}
      <KeyboardSettings />
    {:else if tab === 'account'}
      <AccountSettings />
    {:else if tab === 'people'}
      <PeopleSettings />
    {:else}
    <section>
      <div class="eyebrow">Theme</div>
      <div class="theme"><ThemeChoice /></div>
      <p>Automatic is light or dark, like your system.</p>
    </section>

    <section>
      <div class="eyebrow">Library configuration</div>
      <p>Each document is in one location. Choose the flow that fits how you read. Margin moves your documents when you change this.</p>
      <div class="modes">
        {#each Object.keys(MODES) as LibraryMode[] as m}
          <button class={{ on: app.settings.libraryMode === m }} onclick={() => app.setLibraryMode(m)}>
            <b>{MODES[m].label}</b>
            <span>{MODES[m].blurb}</span>
          </button>
        {/each}
      </div>
    </section>

    <section>
      <div class="eyebrow">After you move a document in the reading view</div>
      <div class="modes two">
        <button class={{ on: app.settings.afterMove === 'next' }} onclick={() => app.updateSettings({ afterMove: 'next' })}>
          <b>Open the next document</b><span>Continue through the list</span>
        </button>
        <button class={{ on: app.settings.afterMove === 'list' }} onclick={() => app.updateSettings({ afterMove: 'list' })}>
          <b>Go back to the list</b><span>Choose the next document yourself</span>
        </button>
      </div>
    </section>

    <section>
      <div class="eyebrow">Open PDFs as</div>
      <div class="modes two">
        <button class={{ on: app.settings.openPdfs === 'pages' }} aria-pressed={app.settings.openPdfs === 'pages'} onclick={() => app.updateSettings({ openPdfs: 'pages' })}>
          <b>Pages</b><span>As they are in the file</span>
        </button>
        <button class={{ on: app.settings.openPdfs === 'text' }} aria-pressed={app.settings.openPdfs === 'text'} onclick={() => app.updateSettings({ openPdfs: 'text' })}>
          <b>Text</b><span>Like an article, with your font and size</span>
        </button>
      </div>
      <p>You can switch in each PDF. A scan has no text and always opens as pages.</p>
    </section>

    <section>
      <div class="eyebrow">Highlighting</div>
      <label class="toggle">
        <input type="checkbox" checked={app.settings.autoHighlight} onchange={(e) => {
          app.updateSettings({ autoHighlight: e.currentTarget.checked });
          // Offline, nothing changed.
          e.currentTarget.checked = app.settings.autoHighlight;
        }} />
        Highlight text as soon as you select it
      </label>
    </section>

    <section>
      <div class="eyebrow">Daily review</div>
      <label class="toggle">
        <input type="checkbox" checked={app.settings.dailyReview} onchange={(e) => {
          app.updateSettings({ dailyReview: e.currentTarget.checked });
          // Offline, nothing changed.
          e.currentTarget.checked = app.settings.dailyReview;
        }} />
        Show a few old highlights each day
      </label>
      {#if app.settings.dailyReview}
        <label class="number">
          Highlights to review each day
          <input class="input" type="number" min="1" max={MOST_REVIEWS} step="1" value={app.settings.reviewCount} onchange={(e) => {
            const n = Math.trunc(e.currentTarget.valueAsNumber);
            if (n) app.updateSettings({ reviewCount: Math.min(MOST_REVIEWS, Math.max(1, n)) });
            e.currentTarget.value = String(app.settings.reviewCount);
          }} />
        </label>
        <p>From 1 to {MOST_REVIEWS}. Another number counts from the next day. The highlights that you have not seen for the longest time come first, at most two from one document.</p>
      {/if}
    </section>

    <section>
      <div class="eyebrow">Import</div>
      <p>Bring your saved links and feeds from Pocket, Instapaper, Raindrop.io, Readwise Reader, a feed reader or a CSV file.</p>
      <div><button class="btn" onclick={() => app.openImport()}>Import from another app</button></div>
    </section>

    <OfflineSettings />

    <SharedDocuments />

    <ExportSettings />

    <NotebookTemplate />

    <ImageCopies />

    <section>
      <div class="eyebrow">Server</div>
      <div class="server">
        <code>{app.server}</code>
        <button class="btn" onclick={() => app.askSignOut()}>Sign out</button>
        <button class="btn" onclick={() => app.changeServer()}>Use a different server</button>
      </div>
      <p>You are signed in as {app.user?.name} ({app.user?.email}).</p>
    </section>
    {/if}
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
    display: flex;
    align-items: center;
    gap: 22px;
    padding: 12px 22px;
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
    max-width: 800px;
  }
  nav {
    display: flex;
    gap: 4px;
  }
  nav button {
    height: 28px;
    padding: 0 12px;
    border-radius: 7px;
    color: var(--muted);
    font-weight: 550;
  }
  nav button:hover {
    background: var(--panel-hover);
  }
  nav button.on {
    background: var(--accent-soft);
    color: var(--accent);
  }
  /* Also for the sections of the other tabs, which are components of their own. */
  .body :global(section) {
    padding: 18px 0;
    border-bottom: 1px solid var(--border);
    display: grid;
    gap: 10px;
  }
  .body :global(section > p) {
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
    background: var(--well);
  }
  .modes button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .modes span {
    font-size: 12px;
    color: var(--muted);
  }
  .theme {
    max-width: 360px;
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .toggle input {
    accent-color: var(--accent);
  }
  .number {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .number .input {
    width: 76px;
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
  @media (max-width: 760px) {
    header {
      padding: 6px 8px;
    }
    .body {
      padding: 0 14px 24px;
    }
    .modes,
    .modes.two {
      grid-template-columns: minmax(0, 1fr);
    }
    .server {
      flex-wrap: wrap;
    }
    code {
      overflow-wrap: anywhere;
    }
  }
</style>
