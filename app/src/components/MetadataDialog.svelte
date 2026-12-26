<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { app } from '../lib/state.svelte';
  import type { Doc, Metadata } from '../lib/types';
  import { publishedDay } from '../lib/util';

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
  let pressedBeside = false;
  let form: HTMLFormElement;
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
    // Not a dialog that opened after this one.
    if (app.editing === doc) app.editing = null;
  }

  /** Closes without saving. Not while a save runs: its answer can be an error. */
  function cancel() {
    if (!busy) close();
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
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') cancel();
    else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      form.requestSubmit();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<!-- A click beside the dialog is the same as Escape. A drag that starts in a field and ends here is not a click. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && cancel()}
>
  <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="metadata-heading">
    <form bind:this={form} onsubmit={submit}>
      <h2 id="metadata-heading">Edit metadata</h2>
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
        <span class="eyebrow">Summary</span>
        <textarea class="input" rows="4" bind:value={values.excerpt}></textarea>
      </label>
      <label>
        <span class="eyebrow">Cover image</span>
        <input class="input" inputmode="url" bind:value={values.image_url} placeholder="https://…" autocomplete="off" autocapitalize="off" spellcheck="false" />
      </label>
      {#if error}<div class="err" role="alert">{error}</div>{/if}
      <div class="row">
        <button type="button" class="btn" disabled={busy} onclick={cancel}>Cancel</button>
        <button class="btn primary" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    padding-top: 9vh;
  }
  .dialog {
    max-height: 86vh;
    overflow-y: auto;
  }
  form {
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
  /* The calendar button of the browser. */
  input[type='date'] {
    color-scheme: dark;
  }
  .err {
    color: var(--danger);
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  @media (max-width: 760px) {
    form {
      padding: 16px 14px;
    }
    .pair {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
