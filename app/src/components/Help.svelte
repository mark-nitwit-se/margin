<script lang="ts">
  import { app } from '../lib/state.svelte';

  const groups: { title: string; keys: [string, string][] }[] = [
    {
      title: 'Everywhere',
      keys: [['⌘K', 'Command palette'], ['A', 'Add a link'], ['U', 'Upload a PDF'], ['/', 'Search'], ['Z', 'Undo'], ['?', 'This list'], ['Esc', 'End Edit Home (start it on Home or with ⌘K)']],
    },
    {
      title: 'Lists',
      keys: [['↓ / J', 'Next document'], ['↑ / K', 'Previous document'], ['↵ / O', 'Open'], ['E', 'Archive'], ['L', 'Later'], ['S', 'Shortlist'], ['⇧E', 'Inbox'], ['F', 'Favorite'], ['B', 'Bump to top'], ['M', 'Toggle seen'], ['⇧M', 'Edit metadata'], ['R', 'Retry a document that failed'], ['#', 'Delete']],
    },
    {
      title: 'Reading',
      keys: [['↓ / ↑', 'Move the paragraph focus'], ['H', 'Highlight the paragraph or selection'], ['N', 'Note on the highlight'], ['⇧N', 'Document note'], ['T', 'Tags'], ['⇧M', 'Edit metadata'], ['⇧H', 'Auto highlighting on or off'], ['⌥ drag', 'Select without a highlight'], ['O', 'Open the original'], [']', 'Toggle the right panel'], ['E / L / S', 'Move the document'], ['R', 'Retry a document that failed'], ['Esc', 'Back to the list']],
    },
  ];
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (app.helpOpen = false)} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={(e) => e.target === e.currentTarget && (app.helpOpen = false)}>
  <div class="dialog">
    <h2>Keyboard shortcuts</h2>
    <div class="cols">
      {#each groups as g}
        <div>
          <div class="eyebrow">{g.title}</div>
          {#each g.keys as [k, label]}
            <div class="row"><span>{label}</span><kbd>{k}</kbd></div>
          {/each}
        </div>
      {/each}
    </div>
  </div>
</div>

<style>
  .overlay {
    padding-top: 9vh;
  }
  .dialog {
    width: min(860px, calc(100vw - 40px));
    padding: 22px;
  }
  h2 {
    margin: 0 0 14px;
    font-size: 17px;
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 26px;
  }
  .eyebrow {
    margin-bottom: 8px;
  }
  .row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    padding: 5px 0;
    color: #c3cfdd;
  }
</style>
