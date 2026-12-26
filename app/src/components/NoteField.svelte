<script lang="ts">
  import { onDestroy } from 'svelte';
  import { connection } from '../lib/connection.svelte';
  import { copy } from '../lib/copy';
  import { isConflict, leaveField } from '../lib/drafts';
  import { noteKey } from '../lib/local';
  import { sync } from '../lib/sync.svelte';

  /**
   * The field for a note of a document or a highlight. It sends the note when the user leaves it. A note that did not reach the
   * server stays in the field as a draft until a sync sends it, and below it is what the user can do. What another device changes never replaces what the
   * user is typing.
   */
  let {
    kind,
    of,
    stored,
    send,
    rows,
    placeholder,
    label,
    plain = false,
    element = $bindable(),
    ondone,
  }: {
    kind: 'document' | 'highlight';
    /** The id of the document or the highlight. */
    of: string;
    /** The note that the server has. */
    stored: string | null;
    /** `base` is the note of the server that the user saw. */
    send: (of: string, note: string, base: string) => void;
    rows: number;
    placeholder: string;
    /** A name above the field. */
    label?: string;
    /** Without a border, as in the Notebook. */
    plain?: boolean;
    element?: HTMLTextAreaElement;
    /** Cmd or Ctrl with Enter. */
    ondone?: () => void;
  } = $props();

  /** What the user types, until the field is left: the text before that, and the note of the server at that time. */
  let typing = $state.raw<{ of: string; text: string; shown: string; base: string } | null>(null);

  const key = $derived(noteKey(kind, of));
  const note = $derived(stored ?? '');
  const draft = $derived(copy.drafts.get(key));
  const conflict = $derived(!!draft && isConflict(draft, note));
  // While a note is on its way there is nothing to say yet.
  const waits = $derived(!!draft && draft.text !== note && (conflict || connection.offline || !copy.sending.has(key)));

  /** The last note of the server, also while this component goes away. */
  let known = '';
  $effect.pre(() => {
    known = note;
  });

  /** The same for `leave`: while a component goes away, a state still gives its value from before. */
  let unsent: typeof typing = null;

  function type(text: string) {
    typing = unsent = typing ? { ...typing, text } : { of, text, shown: draft?.text ?? note, base: draft?.base ?? note };
  }

  function leave() {
    if (!unsent) return;
    const { of, text, shown, base } = unsent;
    typing = unsent = null;
    const next = leaveField(text, shown, known, base);
    if (next === 'forget') copy.setDraft(noteKey(kind, of), null);
    else if (next === 'keep') copy.setDraft(noteKey(kind, of), { text, base });
    else if (next === 'send') send(of, text, base);
  }

  // The field can go away with the focus in it, and then not every browser says that it was left.
  onDestroy(leave);
</script>

{#snippet field()}
  <textarea
    bind:this={element}
    class={plain ? 'plain' : 'input'}
    {rows}
    {placeholder}
    value={typing?.text ?? draft?.text ?? note}
    oninput={(e) => type(e.currentTarget.value)}
    onblur={leave}
    onkeydown={(e) => {
      if (!ondone || e.key !== 'Enter' || !(e.metaKey || e.ctrlKey)) return;
      e.currentTarget.blur();
      ondone();
    }}
  ></textarea>
{/snippet}

{#if label}
  <label><span class="eyebrow">{label}</span>{@render field()}</label>
{:else}
  {@render field()}
{/if}
{#if waits && draft}
  <div class="unsaved" role="status">
    {#if conflict}
      <p>Not saved. This note was changed on another device{note ? ':' : ': it is empty there.'}</p>
      {#if note}<blockquote>{note}</blockquote>{/if}
    {:else}
      <p>{connection.offline ? 'This note waits on this device until you are online again.' : sync.changes ? 'Waits to be sent, after the other changes on this device.' : 'Not saved yet. The note is only on this device.'}</p>
    {/if}
    {#if conflict || !(connection.offline || sync.changes)}<button onclick={() => send(of, draft.text, note)}>{conflict ? 'Save this one' : 'Save'}</button>{/if}
    <button onclick={() => copy.setDraft(key, null)}>Discard</button>
  </div>
{/if}

<style>
  label {
    display: grid;
    gap: 6px;
  }
  .plain {
    width: 100%;
    background: none;
    border: none;
    outline: none;
    resize: none;
    color: var(--muted);
    line-height: 1.45;
    padding: 0;
  }
  .plain:focus {
    color: var(--text);
  }
  .unsaved {
    margin: 6px 0 0;
    color: var(--muted);
    font-size: 12.5px;
  }
  .unsaved p {
    margin: 0;
  }
  blockquote {
    max-height: 120px;
    margin: 4px 0;
    padding-left: 8px;
    border-left: 2px solid var(--border-strong);
    color: var(--text);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    overflow-y: auto;
  }
  .unsaved button {
    margin-right: 8px;
    color: var(--accent);
    font-weight: 600;
  }
  @media (max-width: 760px), (pointer: coarse) {
    .plain {
      min-height: 40px;
      padding: 8px 0;
    }
  }
</style>
