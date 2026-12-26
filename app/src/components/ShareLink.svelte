<script lang="ts">
  import { copyText } from '../lib/util';
  import { app } from '../lib/state.svelte';
  import { Copy } from '@lucide/svelte';

  let {
    link,
    note = '',
    hint = 'Margin shows it only now. Send it in a private message: anyone who has the link can use it.',
  }: { link: string; note?: string; hint?: string } = $props();
  const local = $derived(/^https?:\/\/(localhost|127\.|\[::1\])/.test(link));

  async function copy() {
    if (await copyText(link)) app.toast('Link copied');
    else app.toast('Select the link and copy it by hand', 'error');
  }
</script>

<div class="share">
  <div class="row">
    <input class="input" readonly value={link} aria-label="Link" onfocus={(e) => e.currentTarget.select()} />
    <button type="button" class="btn primary" onclick={copy}><Copy size={14} /> Copy</button>
  </div>
  <p>{note} {hint}</p>
  {#if local}
    <p class="warn">This link only works on this computer. To send one to someone else, open Margin at an address that they can reach, and make the link there.</p>
  {/if}
</div>

<style>
  .share {
    display: grid;
    gap: 8px;
    padding: 12px;
    border-radius: 10px;
    border: 1px solid var(--accent);
    background: var(--accent-soft);
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .btn {
    height: 34px;
  }
  .input {
    font-family: var(--mono);
    font-size: 12px;
  }
  p {
    margin: 0;
    font-size: 12.5px;
    color: var(--muted);
    line-height: 1.5;
  }
  .warn {
    color: var(--text);
  }
</style>
