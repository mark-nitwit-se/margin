<script lang="ts">
  import { app } from '../lib/state.svelte';
  import TagEditor from './TagEditor.svelte';
  import { Tag } from '@lucide/svelte';

  /** The tags of one highlight. Only the highlight that the user tags has a field, because a document can have hundreds. */
  let {
    tags,
    editing,
    onedit,
    onchange,
    ondone,
    input = $bindable(),
  }: { tags: string[]; editing: boolean; onedit: () => void; onchange: (tags: string[]) => void; ondone: () => void; input?: HTMLInputElement } = $props();

  /** The tags of highlights first, the most used ones before the others. Then the tags of documents. */
  const suggest = $derived.by(() => {
    if (!editing) return [];
    const own = [...app.highlightTags].sort((a, b) => b.count - a.count).map((t) => t.name);
    return [...new Set([...own, ...app.tags.map((t) => t.name)])];
  });
</script>

{#if editing}
  <TagEditor {tags} {suggest} {onchange} {ondone} bind:input />
{:else}
  <div class="row">
    {#each tags as tag (tag)}<span class="chip"><span>{tag}</span></span>{/each}
    <button onclick={onedit}><Tag size={12} /> {tags.length ? 'Edit tags' : 'Add tags'}</button>
  </div>
{/if}

<style>
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }
  .chip {
    max-width: 100%;
  }
  .chip span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  button {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 20px;
    padding-right: 4px;
    font-size: 11.5px;
    font-weight: 600;
    color: var(--muted);
  }
  button:hover {
    color: var(--accent);
  }
</style>
