<script lang="ts">
  import { onMount } from 'svelte';
  import { app } from '../lib/state.svelte';

  let url = $state('');
  let busy = $state(false);
  let input: HTMLInputElement;

  onMount(async () => {
    input.focus();
    try {
      const clip = (await navigator.clipboard.readText()).trim();
      if (/^https?:\/\/\S+$/.test(clip) && !url) {
        url = clip;
        input.select();
      }
    } catch {}
  });

  async function submit(e: Event) {
    e.preventDefault();
    if (!url.trim() || busy) return;
    busy = true;
    try {
      await app.save(url.trim());
      app.addOpen = false;
    } catch (err) {
      app.error(err);
    } finally {
      busy = false;
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={(e) => e.target === e.currentTarget && (app.addOpen = false)}>
  <form class="dialog" onsubmit={submit}>
    <div class="eyebrow">Save a link</div>
    <input
      bind:this={input}
      bind:value={url}
      class="input"
      placeholder="https://…"
      spellcheck="false"
      onkeydown={(e) => e.key === 'Escape' && (app.addOpen = false)}
    />
    <div class="row">
      <span>Margin saves a clean copy of the page to read later.</span>
      <button class="btn primary" disabled={busy || !url.trim()}>{busy ? 'Saving…' : 'Save'} <kbd>↵</kbd></button>
    </div>
  </form>
</div>

<style>
  form {
    padding: 18px;
    display: grid;
    gap: 12px;
  }
  .input {
    height: 40px;
    font-size: 15px;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    color: var(--faint);
  }
  .btn kbd {
    border-color: var(--accent-key-line);
    color: inherit;
    background: var(--accent-key);
  }
  @media (max-width: 760px) {
    .btn {
      flex: none;
    }
  }
</style>
