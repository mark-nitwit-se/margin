<script lang="ts">
  import { onDestroy } from 'svelte';
  import { app } from '../lib/state.svelte';
  import { BUILT_IN_TEMPLATE, isBlank, MAX_TEMPLATE, notebook, templateProblem, type NotebookDoc, type NotebookHighlight } from '../lib/template';

  const names: [string, string][] = [
    ['{{title}} {{author}}', 'Of the document'],
    ['{{url}} {{site}}', 'The address and the name of the site'],
    ['{{saved}} {{published}}', 'Dates, such as 2026-01-31'],
    ['{{tags}}', 'As #tag. Of the document, or of the highlight inside highlights'],
    ['{{note}}', 'The note, in the same way'],
    ['{{count}}', 'The number of highlights'],
    ['{{#highlights}} … {{/highlights}}', 'What is between them is there once for each highlight'],
    ['{{quote}}', 'In highlights: the text or the image as a quote, with the page'],
    ['{{text}}', 'In highlights: only the text'],
    ['{{color}} {{page}} {{created}}', 'In highlights: the colour, the page of a PDF, and the date'],
    ['{{#note}} … {{/note}}', 'Only if there is a note. Works with each name'],
    ['{{^note}} … {{/note}}', 'Only if there is none'],
  ];

  const sample: NotebookDoc = {
    title: 'The art of slow reading',
    author: 'Ann Lee',
    url: 'https://example.com/slow-reading',
    site_name: 'Example',
    saved_at: '2026-01-05T10:00:00.000Z',
    published_at: '2025-12-31',
    tags: ['reading', 'long read'],
    note: 'Read again in spring.',
  };
  const marks: NotebookHighlight[] = [
    { text: 'A page that you read twice is worth two that you read once.', note: 'Try this with essays.', tags: ['idea'], color: 'yellow', created_at: '2026-01-06T10:00:00.000Z' },
    { text: 'Read with a pencil.\n\nThen read what you wrote.', note: null, tags: [], color: 'blue', text_page: 12, created_at: '2026-01-07T10:00:00.000Z' },
  ];

  /** What the user has typed and is not saved. */
  let typed = $state<string | null>(null);
  const text = $derived(typed ?? app.settings.notebookTemplate);
  const problem = $derived(isBlank(text) ? null : templateProblem(text));
  const preview = $derived(notebook(text, sample, marks).text);
  let left = $state(false);

  function save() {
    if (typed === null) return;
    // The database cannot store this character.
    const next = typed.replaceAll('\0', '');
    if (next !== app.settings.notebookTemplate) app.updateSettings({ notebookTemplate: next }, 0);
    left = true;
    // Offline, nothing changed, and the text stays here.
    if (app.settings.notebookTemplate === next) typed = null;
  }

  function set(template: string) {
    typed = template;
    save();
  }

  // The field can go away with the focus in it.
  onDestroy(() => app.connected && save());
</script>

<section>
  <div class="eyebrow">Format of a notebook</div>
  <p>
    How the highlights and notes of a document become Markdown: when you copy or download a notebook, and in the export of all highlights. An empty field is the built-in format. In
    the export, each file also has the title, the address and the tags as properties at the top, unless your template starts with a line <code>---</code>.
  </p>
  <textarea
    class="input"
    rows="12"
    maxlength={MAX_TEMPLATE}
    spellcheck="false"
    autocapitalize="off"
    aria-label="Template for a notebook"
    aria-invalid={!!problem}
    aria-describedby="template-problem"
    placeholder="The built-in format"
    value={text}
    oninput={(e) => {
      typed = e.currentTarget.value;
      left = false;
    }}
    onchange={save}
  ></textarea>
  <div id="template-problem" role="status">
    {#if problem}
      <span class="err">Line {problem.line}, position {problem.position}: {problem.message} Until this is right, Margin uses the built-in format.</span>
    {:else if typed !== null && left}
      <span class="err">Not saved. This needs a connection.</span>
    {/if}
  </div>
  <div class="buttons">
    {#if !isBlank(text)}
      <button class="btn" onclick={() => set('')}>Reset to the built-in format</button>
    {:else}
      <button class="btn" onclick={() => set(BUILT_IN_TEMPLATE)}>Start with the built-in format</button>
    {/if}
  </div>
  <p>If you write a property block of your own, a value in it is not quoted: a title with a colon can break the block.</p>
  <h3>Preview</h3>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <pre tabindex="0" aria-label="Preview">{preview}</pre>
  <h3>Names</h3>
  <table class="stack">
    <tbody>
      {#each names as [name, about] (name)}
        <tr><td><code>{name}</code></td><td>{about}</td></tr>
      {/each}
    </tbody>
  </table>
</section>

<style>
  section {
    grid-template-columns: minmax(0, 1fr);
  }
  textarea,
  pre,
  code {
    font-family: var(--mono);
    font-size: 12.5px;
  }
  textarea {
    height: auto;
    padding: 10px 12px;
    line-height: 1.5;
    resize: vertical;
  }
  pre {
    max-height: 320px;
    margin: 0;
    padding: 12px 14px;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--well);
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  h3 {
    margin: 4px 0 0;
    font-size: 12px;
    font-weight: 650;
    color: var(--muted);
  }
  .err {
    color: var(--danger);
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  #template-problem:empty {
    display: none;
  }
  table {
    border-collapse: collapse;
  }
  td {
    padding: 5px 14px 5px 0;
    vertical-align: top;
    color: var(--muted);
  }
  code {
    color: var(--accent);
    overflow-wrap: anywhere;
  }
  p code {
    color: inherit;
  }
</style>
