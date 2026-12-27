<script lang="ts">
  import { onMount } from 'svelte';
  import { characters, MOST_DESCRIPTION, MOST_NAME, topicName } from '../lib/organize';

  /** The name and the description of a topic. */
  let { name = $bindable(), description = $bindable(), first = 'name', onenter }: { name: string; description: string; /** Which field has the focus. */ first?: 'name' | 'description'; /** For fields inside another form. */ onenter?: () => void } = $props();
  let nameField: HTMLInputElement;
  let descriptionField: HTMLInputElement;

  onMount(() => {
    const field = first === 'name' ? nameField : descriptionField;
    field.focus();
    field.select();
  });

  function onKey(e: KeyboardEvent) {
    if (!onenter || e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault();
    e.stopPropagation();
    onenter();
  }
</script>

<label>
  <span class="eyebrow">Name</span>
  <input class="input" bind:this={nameField} bind:value={name} onchange={() => (name = topicName(name))} onkeydown={onKey} maxlength={MOST_NAME + 20} placeholder="Such as ai/agents" autocomplete="off" autocapitalize="off" spellcheck="false" />
</label>
<label>
  <span class="eyebrow">Description</span>
  <input class="input" bind:this={descriptionField} bind:value={description} onkeydown={onKey} placeholder="What belongs in it. The job reads this too." autocomplete="off" />
  {#if characters(description) > MOST_DESCRIPTION - 40}<span class="count">{characters(description)} of {MOST_DESCRIPTION}</span>{/if}
</label>

<style>
  label {
    display: grid;
    gap: 7px;
    min-width: 0;
  }
  .count {
    font-size: 11.5px;
    color: var(--muted);
  }
</style>
