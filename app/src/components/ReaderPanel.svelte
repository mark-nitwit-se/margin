<script lang="ts">
  import { narrow } from '../lib/layout.svelte';
  import type { Marks } from '../lib/marks';
  import { saveMarkNote, saveNote } from '../lib/notes';
  import { app, LOCATION_LABEL } from '../lib/state.svelte';
  import { notebook } from '../lib/template';
  import type { Doc, Highlight } from '../lib/types';
  import { openExternal, publishedInWords, readingTime, relativeDate, saveFile } from '../lib/util';
  import HighlightImage from './HighlightImage.svelte';
  import HighlightTags from './HighlightTags.svelte';
  import NoteField from './NoteField.svelte';
  import OrganizeInfo from './OrganizeInfo.svelte';
  import TagEditor from './TagEditor.svelte';
  import { Copy, Download, Pencil, Share2, X } from '@lucide/svelte';

  /** The panel of the reader: what is known of the document, and its Notebook. The reader opens and closes it. */
  let {
    doc,
    marks,
    highlights,
    panel,
    feedText,
    progress,
    pdfPages,
    tagging = $bindable(),
    noteEl = $bindable(),
    tagInput = $bindable(),
    highlightTagInput = $bindable(),
    onpanel,
    onjump,
    ontag,
    ontake,
    ongone,
  }: {
    doc: Doc;
    marks: Marks;
    /** The list of `marks`, as it shows. */
    highlights: Highlight[];
    panel: 'info' | 'notebook';
    /** The text is that of the feed. */
    feedText: boolean;
    progress: number;
    /** The pages of a PDF are on the screen. */
    pdfPages: boolean;
    /** The highlight whose tags are edited. */
    tagging: string | null;
    /** The fields that a shortcut goes to. */
    noteEl?: HTMLTextAreaElement;
    tagInput?: HTMLInputElement;
    highlightTagInput?: HTMLInputElement;
    onpanel: (to: 'info' | 'notebook' | null) => void;
    onjump: (h: Highlight) => void;
    ontag: (id: string) => void;
    /** The server answered with new values of the document. */
    ontake: (updated: Doc) => void;
    /** The document is not on the server any more. True if its note went along to another one. */
    ongone: () => Promise<boolean>;
  } = $props();

  const saveDocumentNote = (of: string, note: string, base: string) =>
    saveNote('document', of, note, base, (updated) => {
      ontake(updated);
      app.patchLocal(updated);
    }, async () => doc.id === of && doc.status !== 'ready' && ongone());

  /** The title and the author can be edited here too. */
  async function editField(input: HTMLInputElement, field: 'title' | 'author') {
    const value = input.value;
    // A document always has a title.
    if (field === 'author' || value.trim()) {
      try {
        await app.saveMetadata(doc, { [field]: value });
      } catch (e) {
        app.error(e);
      }
    }
    // Shows what is stored, also after an error. Not when the user types again already.
    if (input.value === value) input.value = doc[field] ?? '';
  }

  async function setTags(tags: string[]) {
    const updated = await app.setTags(doc, tags);
    if (updated) ontake(updated);
  }

  /** In the format of the user. If that does not work, the user hears about it and has the built-in one. */
  function markdown() {
    const { text, failed } = notebook(app.settings.notebookTemplate, doc, highlights);
    if (failed) app.toast('Your notebook template did not work, so this is the built-in format. See "Format of a notebook" in Settings.', 'error');
    return text;
  }

  function downloadNotebook() {
    saveFile(new Blob([markdown()], { type: 'text/markdown' }), `${doc.title}.md`);
  }
</script>

<aside class="card">
  <div class="tabs">
    <button class={{ on: panel === 'info' }} onclick={() => onpanel('info')}>Info</button>
    <button class={{ on: panel === 'notebook' }} onclick={() => onpanel('notebook')}>Notebook {highlights.length || ''}</button>
    {#if narrow.current}<button class="icon-btn close" aria-label="Close the panel" onclick={() => onpanel(null)}><X size={17} /></button>{/if}
  </div>
  {#if panel === 'info'}
    <div class="pane">
      {#if app.canDescribe(doc)}<OrganizeInfo {doc} />{/if}
      <label>
        <span class="eyebrow">Title</span>
        <input class="input" value={doc.title} disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'title')} />
      </label>
      <label>
        <span class="eyebrow">Author</span>
        <input class="input" value={doc.author ?? ''} placeholder="Unknown" disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'author')} />
      </label>
      {#if !doc.deleted_at}
        <div class="edit">
          <button class="btn" title={app.withKey('Edit metadata', 'reading.metadata')} disabled={!app.canEditMetadata(doc)} onclick={() => app.editMetadata(doc)}><Pencil size={13} /> Edit metadata</button>
          <button class="btn" title={app.withKey('Share highlights', 'reading.share')} onclick={() => app.openShare(doc)}><Share2 size={13} /> Share highlights…</button>
        </div>
      {/if}
      <div class="field">
        <span class="eyebrow">Tags</span>
        <TagEditor tags={doc.tags} onchange={setTags} bind:input={tagInput} />
      </div>
      <div>
        <NoteField label="Document note" kind="document" of={doc.id} stored={doc.note} send={saveDocumentNote} rows={4} placeholder="Your thoughts about this document…" bind:element={noteEl} />
      </div>
      <dl>
        <dt>Location</dt>
        <dd>{LOCATION_LABEL[doc.location]}</dd>
        <dt>Type</dt>
        <dd class="cap">{doc.category}</dd>
        <dt>Saved</dt>
        <dd>{new Date(doc.saved_at).toLocaleDateString(undefined, { dateStyle: 'medium' })} ({relativeDate(doc.saved_at)})</dd>
        {#if doc.published_at}
          <dt>Published</dt>
          <dd>{publishedInWords(doc.published_at)}</dd>
        {/if}
        {#if doc.word_count}
          <dt>Length</dt>
          <dd>{doc.word_count.toLocaleString()} words · {readingTime(doc.word_count)}</dd>
        {/if}
        {#if doc.category === 'rss'}
          <dt>Text</dt>
          <dd>{feedText ? 'From the feed' : 'Full article'}</dd>
        {/if}
        {#if doc.images?.length}
          <dt>Images</dt>
          <dd>{doc.images.length} stored</dd>
        {/if}
        <dt>Progress</dt>
        <dd>{Math.round(progress * 100)}%</dd>
        {#if doc.url}
          <dt>Address</dt>
          <dd><button class="src" onclick={() => openExternal(doc.url!)}>{doc.url}</button></dd>
        {/if}
        {#if doc.read_from}
          <dt>Read from</dt>
          <dd><button class="src" onclick={() => openExternal(doc.read_from!)}>{doc.read_from}</button></dd>
        {/if}
      </dl>
    </div>
  {:else}
    <div class="pane">
      {#if highlights.length}
        <div class="nb-actions">
          <button class="btn" onclick={() => app.copyText(markdown(), 'Notebook copied as Markdown')}><Copy size={13} /> Copy</button>
          <button class="btn" onclick={downloadNotebook}><Download size={13} /> Markdown</button>
        </div>
      {/if}
      {#each highlights as h (h.id)}
        <div class="nb hl-{h.color}">
          <button class="nb-text" onclick={() => onjump(h)}>
            {#if h.image}<HighlightImage {h} images={doc.images} />{/if}
            <span>{h.text}</span>
          </button>
          {#if doc.category === 'pdf'}<span class="nb-page">{h.page ? `Page ${h.page}` : h.text_page ? `Text, page ${h.text_page}` : 'Text'}</span>{/if}
          <NoteField kind="highlight" of={h.id} stored={h.note} send={(of, note, base) => saveMarkNote(marks, of, note, base)} rows={h.note ? Math.min(6, Math.ceil(h.note.length / 34)) : 1} placeholder="Add a note…" plain />
          <HighlightTags
            tags={h.tags}
            editing={tagging === h.id}
            onedit={() => ontag(h.id)}
            onchange={(tags) => marks.setTags(h, tags)}
            ondone={() => (tagging = null)}
            bind:input={highlightTagInput}
          />
        </div>
      {:else}
        <div class="empty small">
          <strong>No highlights</strong>
          {#if pdfPages}
            <span>Select text to highlight it.</span>
          {:else}
            <span>
              Select text to highlight it.
              {#if app.keyOf('reading.highlight')}Or use <kbd>↓</kbd> to move through paragraphs and press <kbd>{app.keyOf('reading.highlight')}</kbd>.{/if}
            </span>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</aside>

<style>
  aside {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 9px 10px 0;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    padding: 6px 10px 9px;
    font-weight: 620;
    color: var(--muted);
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
  }
  .tabs button.on {
    color: var(--text);
    border-color: var(--accent);
  }
  .pane {
    flex: 1;
    overflow-y: auto;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  label,
  .field {
    display: grid;
    gap: 6px;
  }
  dl {
    display: grid;
    grid-template-columns: 76px minmax(0, 1fr);
    gap: 8px 10px;
    margin: 4px 0 0;
    padding-top: 14px;
    border-top: 1px solid var(--border);
  }
  dt {
    color: var(--faint);
  }
  dd {
    margin: 0;
    color: var(--detail);
    overflow-wrap: anywhere;
  }
  .edit {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .cap {
    text-transform: capitalize;
  }
  .src {
    color: var(--accent);
    text-align: left;
    overflow-wrap: anywhere;
  }
  .nb-actions {
    display: flex;
    gap: 6px;
  }
  .nb {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    padding-left: 11px;
    border-left: 2.5px solid var(--bar);
  }
  .nb-text {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    text-align: left;
    font-family: var(--serif);
    font-size: 14.5px;
    line-height: 1.45;
    color: var(--excerpt);
  }
  .nb-page {
    color: var(--faint);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }
  .empty.small {
    padding: 40px 6px;
  }
  .empty span {
    line-height: 1.7;
  }

  /* It opens over the text, below the bar. `--bar` is the measured height of the bar, `--edge` the border above it: see `Reader.svelte`. */
  @media (max-width: 899px) {
    aside {
      position: absolute;
      top: calc(var(--edge) + var(--bar));
      right: 0;
      bottom: 0;
      z-index: 25;
      width: min(320px, 100%);
      background: var(--panel-solid);
      box-shadow: var(--shadow-menu);
    }
    .close {
      margin: -4px 0 0 auto;
      padding: 0;
    }
  }
  @media (max-width: 760px) {
    aside {
      width: 100%;
      box-shadow: none;
    }
  }
  @media (max-width: 760px), (pointer: coarse) {
    dl {
      align-items: center;
    }
  }
</style>
