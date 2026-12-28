<script lang="ts">
  import { onMount } from 'svelte';
  import { phone } from './lib/layout.svelte';
  import { isPaletteKey } from './lib/shortcuts';
  import { app } from './lib/state.svelte';
  import { isTyping } from './lib/util';
  import Connect from './components/Connect.svelte';
  import SignIn from './components/SignIn.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import TopBar from './components/TopBar.svelte';
  import Home from './components/Home.svelte';
  import ReviewView from './components/ReviewView.svelte';
  import DocList from './components/DocList.svelte';
  import Reader from './components/Reader.svelte';
  import AddDialog from './components/AddDialog.svelte';
  import BulkDialog from './components/BulkDialog.svelte';
  import ConfirmDialog from './components/ConfirmDialog.svelte';
  import LogDialog from './components/LogDialog.svelte';
  import MetadataDialog from './components/MetadataDialog.svelte';
  import OrganizeDialog from './components/OrganizeDialog.svelte';
  import Palette from './components/Palette.svelte';
  import Help from './components/Help.svelte';
  import Problems from './components/Problems.svelte';
  import Toasts from './components/Toasts.svelte';
  import FeedsView from './components/FeedsView.svelte';
  import HighlightsView from './components/HighlightsView.svelte';
  import SettingsView from './components/SettingsView.svelte';
  import ShareDialog from './components/ShareDialog.svelte';
  import TopicDialog from './components/TopicDialog.svelte';
  import TopicsView from './components/TopicsView.svelte';
  import ViewsScreen from './components/ViewsScreen.svelte';
  import ImportView from './components/ImportView.svelte';

  let ready = $state(false);
  let fileInput = $state<HTMLInputElement>();
  let dragging = $state(false);

  onMount(async () => {
    await app.init();
    ready = true;
  });

  // Whatever changes the place, the address follows.
  $effect(() => app.writeAddress());

  const drawerOpen = $derived(phone.current && app.menuOpen);

  // The sidebar is always there in a wide window, so there is no menu that could stay open.
  $effect(() => {
    if (!phone.current) app.menuOpen = false;
  });

  // The focus was in the menu, so it goes back to the button of the menu. Not when a dialog or a field of the new screen has it.
  $effect(() => {
    if (!drawerOpen) return;
    return () =>
      setTimeout(() => {
        const at = document.activeElement;
        if (!app.dialogOpen && (!at || at === document.body || at.closest('aside'))) document.querySelector<HTMLElement>('.top-bar .menu')?.focus();
      });
  });

  const closeMenu = () => (app.menuOpen = false);

  /** Escape is for the dialog on top, or else for the menu. The screen behind them must not see the key: it would act on it too. */
  function onKeyFirst(e: KeyboardEvent) {
    if (e.key !== 'Escape' || e.isComposing) return;
    const modal = app.modals.at(-1);
    if (!modal && !drawerOpen) return;
    e.stopImmediatePropagation();
    if (!modal) return closeMenu();
    e.preventDefault();
    // A key that is held down must not close one dialog after the other.
    if (!e.repeat) modal.escape();
  }

  function onKey(e: KeyboardEvent) {
    if (!app.connected) return;
    if (isPaletteKey(e)) {
      e.preventDefault();
      // A command of the palette on top of a dialog could take its screen away, and lose what the user typed.
      if (app.paletteOpen || !app.modals.length) app.paletteOpen = !app.paletteOpen;
      return;
    }
    if (isTyping(e) || app.dialogOpen) return;
    const action = app.actionFor(e, 'everywhere');
    if (!action) return;
    e.preventDefault();
    switch (action) {
      case 'everywhere.add':
        app.addOpen = true;
        break;
      case 'everywhere.upload':
        fileInput?.click();
        break;
      case 'everywhere.search':
        app.navigate({ kind: 'search', q: '' });
        break;
      case 'everywhere.review':
        // A user who turned it off does not want to see it because of a wrong key.
        if (app.settings.dailyReview) app.navigate({ kind: 'review' });
        break;
      case 'everywhere.topics':
        app.navigate({ kind: 'topics' });
        break;
      case 'everywhere.help':
        app.helpOpen = true;
        break;
      case 'everywhere.undo':
        app.undo();
        break;
    }
  }

  async function uploadFiles(files: FileList | File[] | null) {
    for (const file of Array.from(files ?? [])) {
      try {
        await app.upload(file);
      } catch (e) {
        app.error(e);
      }
    }
  }

  const isPdf = (f: File) => f.type === 'application/pdf' || f.name.toLowerCase().endsWith('.pdf');

  function onDrop(e: DragEvent) {
    e.preventDefault();
    dragging = false;
    const url = e.dataTransfer?.getData('text/uri-list') || '';
    const files = Array.from(e.dataTransfer?.files ?? []);
    if (files.length) {
      // PDFs are saved. Other files are an export of another app: the Import screen reads them.
      const pdfs = files.filter(isPdf);
      const others = files.filter((f) => !isPdf(f));
      if (pdfs.length) uploadFiles(pdfs);
      if (others.length) app.openImport(others);
    } else if (url.startsWith('http')) app.save(url).catch((err) => app.error(err));
  }
</script>

<!-- The window of the desktop app can stay visible all night. -->
<svelte:document onvisibilitychange={() => !document.hidden && app.lookAtDay()} />
<svelte:window
  onfocus={() => app.lookAtDay()}
  onkeydowncapture={onKeyFirst}
  onkeydown={onKey}
  onhashchange={() => app.openLinkInAddress()}
  onpopstate={() => app.readAddress()}
  onclick={() => {
    // Buttons do not keep the focus, so that single-key shortcuts always go to the list or the document. In a dialog there is neither.
    if (app.modals.length) return;
    const el = document.activeElement as HTMLElement | null;
    if (el?.tagName === 'BUTTON') el.blur();
  }}
/>

{#if !ready}
  <div class="boot"></div>
{:else if app.screen === 'server'}
  <Connect />
{:else if app.screen !== 'app'}
  {#key app.screen}<SignIn />{/key}
{:else}
  <!-- No role: it is only the place where a file can be dropped, and the sidebar has a button for the same. With the role `application`,
       a screen reader turns off its keys for reading, also in an article. -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="shell"
    inert={app.modals.length > 0}
    ondragover={(e) => {
      e.preventDefault();
      dragging = true;
    }}
    ondragleave={() => (dragging = false)}
    ondrop={onDrop}
  >
    <div class="drag" data-tauri-drag-region></div>
    <Sidebar onupload={() => fileInput?.click()} onclose={closeMenu} />
    {#if drawerOpen}
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class="backdrop" onclick={closeMenu}></div>
    {/if}
    <main inert={drawerOpen}>
      {#if phone.current && !app.openDocId}<TopBar />{/if}
      {#if app.openDocId}
        {#key app.openDocId}
          <Reader id={app.openDocId} />
        {/key}
      {:else if app.view.kind === 'home'}
        <Home />
      {:else if app.view.kind === 'feeds'}
        <FeedsView />
      {:else if app.view.kind === 'highlights'}
        <HighlightsView />
      {:else if app.view.kind === 'review'}
        <ReviewView />
      {:else if app.view.kind === 'topics'}
        <TopicsView />
      {:else if app.view.kind === 'views'}
        <ViewsScreen />
      {:else if app.view.kind === 'settings'}
        <SettingsView />
      {:else if app.view.kind === 'import'}
        <ImportView />
      {:else}
        <DocList />
      {/if}
    </main>
    {#if dragging}
      <div class="drop">Drop a PDF or a link to save it, or an export file to import it</div>
    {/if}
  </div>
  <input bind:this={fileInput} type="file" accept="application/pdf" multiple hidden onchange={(e) => uploadFiles(e.currentTarget.files)} />
  {#if app.addOpen}<AddDialog />{/if}
  {#if app.paletteOpen}<Palette onupload={() => fileInput?.click()} />{/if}
  {#if app.helpOpen}<Help />{/if}
  {#if app.editing}<MetadataDialog doc={app.editing} />{/if}
  {#if app.sharing}<ShareDialog doc={app.sharing} />{/if}
  {#if app.describing}<OrganizeDialog doc={app.describing} />{/if}
  {#if app.logOf}<LogDialog doc={app.logOf} />{/if}
  {#if app.topicEditing}<TopicDialog edit={app.topicEditing} />{/if}
  {#if app.bulkList}<BulkDialog list={app.bulkList} />{/if}
  {#if app.leaving}
    <ConfirmDialog title="Sign out" action="Sign out" danger onconfirm={app.leaving.go} onclose={() => (app.leaving = null)}>
      <p>Not on the server: {app.leaving.lost}. This is only on this device, and it is lost if you sign out.</p>
    </ConfirmDialog>
  {/if}
  {#if app.problemsOpen}<Problems />{/if}
  <!-- `Dialog.svelte` puts every dialog here, also one of a screen, because the shell is inert under it. -->
  <div id="modals"></div>
  <Toasts />
{/if}

<style>
  .shell {
    display: grid;
    grid-template-columns: 236px minmax(0, 1fr);
    gap: 12px;
    height: 100%;
    /* The insets are for a phone on its side. */
    padding: 12px max(12px, env(safe-area-inset-right, 0px)) max(12px, env(safe-area-inset-bottom, 0px)) max(12px, env(safe-area-inset-left, 0px));
  }
  main {
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .drag {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    height: 12px;
  }
  .boot {
    height: 100%;
  }
  .drop {
    position: fixed;
    inset: 12px;
    z-index: 60;
    display: grid;
    place-items: center;
    border: 2px dashed var(--accent);
    border-radius: 16px;
    background: var(--drop);
    color: var(--accent);
    font-size: 17px;
    font-weight: 600;
    pointer-events: none;
  }
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 40;
    background: var(--overlay);
  }
  @media (max-width: 760px) {
    /* A phone has no window to drag, and the strip would take the taps on the top bar. */
    .drag {
      display: none;
    }
    .shell {
      grid-template-columns: minmax(0, 1fr);
      padding: env(safe-area-inset-top, 0px) env(safe-area-inset-right, 0px) env(safe-area-inset-bottom, 0px) env(safe-area-inset-left, 0px);
    }
  }
</style>
