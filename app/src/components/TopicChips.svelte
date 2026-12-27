<script lang="ts">
  import { app } from '../lib/state.svelte';

  /** `inRow`: in a row of a list, where the Tab key goes from list to list and not through every row. */
  let { topics, inRow = false }: { topics: string[]; inRow?: boolean } = $props();
</script>

<!-- The names can be from a job: they are text, and a chip says that it is a topic. -->
{#each topics as name (name)}
  <button class="chip topic" tabindex={inRow ? -1 : undefined} title={`Topic: ${name}`} onclick={() => app.navigate({ kind: 'topic', topic: name })}><span>{name}</span></button>
{/each}

<style>
  .topic {
    position: relative;
    flex: none;
    max-width: min(100%, 220px);
    min-width: 0;
    min-height: 0;
    /* One step stronger than the line around it: `--muted` is too weak on the chip in a row that has the focus. */
    color: var(--nav);
    background: var(--tint);
  }
  .topic:hover {
    color: var(--accent);
    background: var(--accent-soft);
  }
  span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  /* The chip stays small, and the place for a finger is larger. */
  @media (max-width: 760px), (pointer: coarse) {
    .topic {
      height: 26px;
    }
    .topic::after {
      content: '';
      position: absolute;
      inset: -7px 0;
    }
  }
</style>
