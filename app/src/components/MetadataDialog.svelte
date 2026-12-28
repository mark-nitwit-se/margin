<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { app } from '../lib/state.svelte';
  import type { Doc, Metadata } from '../lib/types';
  import { publishedDay } from '../lib/util';
  import Dialog, { dialogLife } from './Dialog.svelte';

  let { doc }: { doc: Doc } = $props();

  // The values when the dialog opened. Only what is different from them is sent, so a job that ends in the meantime keeps the rest.
  const before: Metadata = untrack(() => ({
    title: doc.title,
    author: doc.author ?? '',
    site_name: doc.site_name ?? '',
    published_at: publishedDay(doc.published_at),
    excerpt: doc.excerpt ?? '',
    image_url: doc.image_url ?? '',
  }));
  let values = $state({ ...before });
  let busy = $state(false);
  let error = $state('');
  let box = $state<HTMLElement>();
  const life = dialogLife((e) => (error = e.message));
  let titleInput: HTMLInputElement;

  const changes = $derived.by(() => {
    const fields = Object.keys(before) as (keyof Metadata)[];
    return Object.fromEntries(fields.filter((f) => values[f].trim() !== before[f].trim()).map((f) => [f, values[f].trim()])) as Partial<Metadata>;
  });
  const changed = $derived(Object.keys(changes).length > 0);

  onMount(() => {
    titleInput.focus();
    titleInput.select();
  });

  function close() {
    if (!life.gone) app.editing = null;
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (busy) return;
    if (!changed) return close();
    busy = true;
    error = '';
    try {
      await app.saveMetadata(doc, changes);
      close();
    } catch (err) {
      life.failed(err);
    } finally {
      busy = false;
    }
  }

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      (box as HTMLFormElement).requestSubmit();
    }
  }
</script>

<Dialog label="Edit metadata" name="metadata" top="9vh" {busy} onclose={close} {onkey} onsubmit={submit} bind:box>
  <h2>Edit metadata</h2>
  <label>
    <span class="eyebrow">Title</span>
    <input class="input" bind:this={titleInput} bind:value={values.title} autocomplete="off" />
  </label>
  <label>
    <span class="eyebrow">Author</span>
    <input class="input" bind:value={values.author} placeholder="Unknown" autocomplete="off" />
  </label>
  <div class="pair">
    <label>
      <span class="eyebrow">Source</span>
      <input class="input" bind:value={values.site_name} placeholder="The name of the site" autocomplete="off" />
    </label>
    <label>
      <span class="eyebrow">Published</span>
      <input class="input" type="date" max="9999-12-31" bind:value={values.published_at} />
    </label>
  </div>
  <label>
    <!-- Not the summary of a job, which is in `OrganizeDialog.svelte`. -->
    <span class="eyebrow">Summary from the page</span>
    <textarea class="input" rows="4" bind:value={values.excerpt}></textarea>
  </label>
  <label>
    <span class="eyebrow">Cover image</span>
    <input class="input" inputmode="url" bind:value={values.image_url} placeholder="https://…" autocomplete="off" autocapitalize="off" spellcheck="false" />
  </label>
  {#if error}<div class="err" role="alert">{error}</div>{/if}
  <div class="dialog-buttons">
    <button type="button" class="btn" disabled={busy} onclick={close}>Cancel</button>
    <button class="btn primary" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
  </div>
</Dialog>

<style>
  :global(.dialog.metadata) {
    max-height: 86vh;
    overflow-y: auto;
    display: grid;
    gap: 14px;
    padding: 20px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  label {
    display: grid;
    gap: 7px;
    min-width: 0;
  }
  .pair {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 170px;
    gap: 12px;
  }
  @media (max-width: 760px) {
    :global(.dialog.metadata) {
      padding: 16px 14px;
    }
    .pair {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
