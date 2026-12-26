<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { focusAfterKey } from '../lib/util';
  import { X } from '@lucide/svelte';

  let {
    tags,
    onchange,
    input = $bindable(),
    suggest,
    ondone,
  }: {
    tags: string[];
    onchange: (tags: string[]) => void;
    input?: HTMLInputElement;
    /** Tags to offer as buttons below the field, the best ones first. Without them, the field has the list of the browser. */
    suggest?: string[];
    /** Escape, or Enter without a text. */
    ondone?: () => void;
  } = $props();

  /** The most buttons with tags. */
  const OFFERED = 8;

  let draft = $state('');
  /** The offered tag that Enter takes, chosen with the arrow keys. */
  let chosenName = $state('');

  const clean = (text: string) => text.trim().toLowerCase().replace(/^#/, '').trim();

  const offered = $derived.by(() => {
    if (!suggest) return [];
    const typed = clean(draft);
    const fits = suggest.filter((t) => t.includes(typed) && t !== typed && !tags.includes(t));
    return [...fits.filter((t) => t.startsWith(typed)), ...fits.filter((t) => !t.startsWith(typed))].slice(0, OFFERED);
  });

  /** By its name, because a sync can bring other tags while the field is open. */
  const chosen = $derived(offered.indexOf(chosenName));

  function put(name: string) {
    draft = '';
    chosenName = '';
    if (name && !tags.includes(name)) onchange([...tags, name]);
  }

  const add = () => put(clean(draft));

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Enter' && offered[chosen]) {
      e.preventDefault();
      put(offered[chosen]);
    } else if (e.key === 'Enter' || e.key === ',') {
      e.preventDefault();
      if (e.key === 'Enter' && !draft.trim() && ondone && !e.repeat) end(e);
      else add();
    } else if (e.key === 'Backspace' && !draft && tags.length) {
      onchange(tags.slice(0, -1));
    } else if (e.key === 'Escape') {
      e.stopPropagation();
      end(e);
    } else if (offered.length && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
      e.preventDefault();
      // One step more than there are tags: none of them.
      const n = offered.length + 1;
      chosenName = offered[((chosen + 1 + (e.key === 'ArrowDown' ? 1 : -1) + n) % n) - 1] ?? '';
    }
  }

  function end(e: KeyboardEvent) {
    (e.target as HTMLElement).blur();
    ondone?.();
  }

  function remove(e: MouseEvent, tag: string) {
    onchange(tags.filter((t) => t !== tag));
    focusAfterKey(e, () => input);
  }
</script>

<div class="tags">
  {#each tags as tag}
    <span class="chip"><span class="name">{tag}</span><button onclick={(e) => remove(e, tag)} aria-label="Remove {tag}"><X size={11} /></button></span>
  {/each}
  <input
    bind:this={input}
    bind:value={draft}
    onkeydown={onKey}
    oninput={() => (chosenName = '')}
    onblur={add}
    placeholder={tags.length ? '' : 'Add a tag…'}
    aria-label="Add a tag"
    list={suggest ? undefined : 'all-tags'}
    autocapitalize="off"
  />
  {#if !suggest}
    <datalist id="all-tags">
      {#each app.tags as t}<option value={t.name}></option>{/each}
    </datalist>
  {/if}
</div>
{#if offered.length}
  <!-- The field keeps the focus, or it would add the text that is typed so far. -->
  <div class="offered" role="group" aria-label="Tags to add">
    {#each offered as tag, i (tag)}
      <button class={['chip', i === chosen && 'chosen']} tabindex="-1" onmousedown={(e) => e.preventDefault()} onclick={() => put(tag)}><span class="name">{tag}</span></button>
    {/each}
  </div>
{/if}

<style>
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    align-items: center;
    padding: 6px 8px;
    min-width: 0;
    min-height: 34px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--field);
  }
  .tags:focus-within {
    border-color: var(--accent);
  }
  .chip {
    max-width: 100%;
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tags .chip button {
    display: grid;
    color: inherit;
    opacity: 0.7;
  }
  .offered {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    min-width: 0;
  }
  .offered .chip {
    color: var(--muted);
    background: var(--tint);
  }
  .offered .chip:hover,
  .offered .chosen {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .offered .chosen {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
  input {
    flex: 1;
    min-width: 70px;
    background: none;
    border: none;
    outline: none;
    height: 20px;
  }
  /* Room for a finger on the button that removes a tag. */
  @media (max-width: 760px), (pointer: coarse) {
    .chip {
      height: 40px;
      font-size: 13px;
    }
    .tags .chip {
      padding-right: 0;
    }
    .tags .chip button {
      place-items: center;
    }
    input {
      height: 40px;
    }
  }
</style>
