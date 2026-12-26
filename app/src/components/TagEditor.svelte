<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { X } from '@lucide/svelte';

  let { tags, onchange, input = $bindable() }: { tags: string[]; onchange: (tags: string[]) => void; input?: HTMLInputElement } = $props();
  let draft = $state('');

  function add() {
    const name = draft.trim().toLowerCase().replace(/^#/, '');
    draft = '';
    if (name && !tags.includes(name)) onchange([...tags, name]);
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ',') {
      e.preventDefault();
      add();
    } else if (e.key === 'Backspace' && !draft && tags.length) {
      onchange(tags.slice(0, -1));
    } else if (e.key === 'Escape') {
      e.stopPropagation();
      (e.target as HTMLElement).blur();
    }
  }
</script>

<div class="tags">
  {#each tags as tag}
    <span class="chip">{tag}<button onclick={() => onchange(tags.filter((t) => t !== tag))} aria-label="Remove {tag}"><X size={11} /></button></span>
  {/each}
  <input bind:this={input} bind:value={draft} onkeydown={onKey} onblur={add} placeholder={tags.length ? '' : 'Add a tag…'} list="all-tags" />
  <datalist id="all-tags">
    {#each app.tags as t}<option value={t.name}></option>{/each}
  </datalist>
</div>

<style>
  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    align-items: center;
    padding: 6px 8px;
    min-height: 34px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: rgba(4, 9, 16, 0.6);
  }
  .tags:focus-within {
    border-color: var(--accent);
  }
  .chip button {
    display: grid;
    color: inherit;
    opacity: 0.7;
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
      padding-right: 0;
      font-size: 13px;
    }
    .chip button {
      place-items: center;
    }
    input {
      height: 40px;
    }
  }
</style>
