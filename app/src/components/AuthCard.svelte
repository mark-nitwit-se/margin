<script lang="ts">
  import type { Snippet } from 'svelte';
  import { BookOpenText } from '@lucide/svelte';

  let { onsubmit, children }: { onsubmit: () => void; children: Snippet } = $props();
</script>

<!-- The card of the screens before a user is signed in. -->
<div class="wrap">
  <div class="drag" data-tauri-drag-region></div>
  <form
    class="card"
    onsubmit={(e) => {
      e.preventDefault();
      onsubmit();
    }}
  >
    <div class="logo"><BookOpenText size={22} /> Margin</div>
    {@render children()}
  </form>
</div>

<style>
  .wrap {
    height: 100%;
    overflow-y: auto;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  .drag {
    position: fixed;
    top: 0;
    left: 0;
    right: 0;
    height: 28px;
  }
  form {
    width: min(390px, 100%);
    padding: 28px;
    display: grid;
    gap: 16px;
  }
  .logo {
    display: flex;
    align-items: center;
    gap: 9px;
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.02em;
  }
  .logo :global(svg) {
    color: var(--accent);
  }
  form :global(h1) {
    margin: 0;
    font-size: 16px;
    font-weight: 680;
  }
  form :global(h1 + p) {
    margin-top: -8px;
  }
  form :global(p) {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  form :global(label) {
    display: grid;
    gap: 6px;
  }
  form :global(.btn) {
    justify-content: center;
    height: 36px;
  }
  form :global(.err) {
    color: var(--danger);
    line-height: 1.45;
  }
  form :global(.notice) {
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    line-height: 1.45;
  }
  form :global(.foot) {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 6px 14px;
    font-size: 12.5px;
    color: var(--faint);
  }
  form :global(.link) {
    color: var(--accent);
  }
  form :global(.link:hover) {
    text-decoration: underline;
  }
  @media (max-width: 760px) {
    .wrap {
      padding: calc(12px + env(safe-area-inset-top, 0px)) 12px calc(12px + env(safe-area-inset-bottom, 0px));
    }
    form {
      padding: 22px 18px;
    }
  }
</style>
