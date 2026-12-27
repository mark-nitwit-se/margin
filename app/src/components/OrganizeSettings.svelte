<script lang="ts">
  import { connection } from '../lib/connection.svelte';
  import { StuckError } from '../lib/order';
  import { app } from '../lib/state.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let section: HTMLElement;
  let removing = $state(false);

  async function remove() {
    try {
      await app.removeOrganized();
    } catch (e) {
      if (!(e instanceof StuckError)) throw e;
      // With the button "Show", which leads to the change that is in the way. The dialog closes, because that opens another one.
      app.error(e);
    }
  }

  // The command palette opens Settings at this section.
  $effect(() => {
    if (app.view.kind === 'settings' && app.view.section === 'organize') section.scrollIntoView({ block: 'start' });
  });
</script>

<section bind:this={section}>
  <div class="eyebrow">Organize</div>
  <p>A job on your own computer can read your documents with Claude Code, and write summaries and topics for them. This server calls no model. The text of your documents goes to Anthropic, under your account there.</p>
  <p>How to set it up is in the manual, <code>docs/ORGANIZE.md</code>, which comes with the code of Margin.</p>
  <div><button class="btn danger" onclick={() => connection.mayChange() && (removing = true)}>Remove everything the job wrote</button></div>
</section>

{#if removing}
  <ConfirmDialog title="Remove everything the job wrote" action="Remove everything" danger hold onconfirm={remove} onclose={() => (removing = false)}>
    <p>What goes: the summary, kind, language, problem and topics of each document, unless you set them there by hand. Corrected titles go back to what they were. Topics that were added with a token are deleted with their descriptions, also those that you added with <code>margin topics add</code>.</p>
    <p>What stays: what you set by hand on a document, with its topics, and topics that you made or changed in the app. Your tags, notes and highlights too.</p>
    <p>There is no undo for all of it at once. The job can write it again, but not the descriptions of topics.</p>
  </ConfirmDialog>
{/if}

<style>
  code {
    font-family: var(--mono);
    font-size: 12.5px;
  }
</style>
