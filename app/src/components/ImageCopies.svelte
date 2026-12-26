<script lang="ts">
  import { onMount } from 'svelte';
  import { api, OfflineError } from '../lib/api';
  import { app } from '../lib/state.svelte';

  /** `documents` have images without copies. `running` wait for their copies already. Empty until the server answers. */
  let images = $state<{ documents: number; running: number } | null>(null);
  let starting = $state(false);
  let section: HTMLElement;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let gone = false;

  const articles = (n: number) => (n === 1 ? '1 article' : `${n.toLocaleString()} articles`);

  onMount(() => {
    // Offline, the section has no number, and there is nothing to tell.
    load().catch((e) => e instanceof OfflineError || app.error(e));
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  });

  // The command palette opens Settings at this section.
  $effect(() => {
    if (app.view.kind === 'settings' && app.view.section === 'images') section.scrollIntoView({ block: 'center' });
  });

  async function load() {
    images = await api.missingImages();
    if (images.running > 0) again();
  }

  /** Looks again a little later, only while images are copied and Settings is open. */
  function again() {
    clearTimeout(timer);
    // The server may be restarting. Then this tries once more.
    if (!gone) timer = setTimeout(() => load().catch(again), (images?.running ?? 0) > 100 ? 5000 : 2000);
  }

  async function copy() {
    starting = true;
    try {
      await api.copyMissingImages();
      await load();
    } catch (e) {
      app.error(e);
    } finally {
      starting = false;
    }
  }
</script>

<section bind:this={section}>
  <div class="eyebrow">Images</div>
  <p>When you save an article, Margin copies its images to your server. They stay when the original site removes them. Articles that you saved before Margin did this can get their copies here.</p>
  {#if images}
    {#if images.running > 0}
      <div class="row">
        <button class="btn" disabled>Copy images</button>
        <span role="status">Copying images of {articles(images.running)}</span>
      </div>
    {:else if images.documents > 0}
      <div class="row">
        <button class="btn" disabled={starting} onclick={copy}>Copy images</button>
        <span>{articles(images.documents)} {images.documents === 1 ? 'has no copies of its images' : 'have no copies of their images'}</span>
      </div>
    {:else}
      <p role="status">All articles have copies of their images</p>
    {/if}
  {/if}
</section>

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 12px;
  }
</style>
