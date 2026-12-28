<script lang="ts">
  import { app } from '../lib/state.svelte';
</script>

<div class="toasts">
  {#each app.toasts as t (t.id)}
    <div class={['toast', t.kind === 'error' && 'error']}>
      <span>{t.text}</span>
      {#if t.undo}
        <button onclick={t.undo}>Undo {#if app.keyOf('everywhere.undo')}<kbd>{app.keyOf('everywhere.undo')}</kbd>{/if}</button>
      {/if}
      {#if t.action}<button onclick={t.action.run}>{t.action.label}</button>{/if}
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    bottom: 22px;
    left: 50%;
    transform: translateX(-50%);
    z-index: 80;
    display: grid;
    gap: 8px;
    justify-items: center;
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 9px 14px;
    border-radius: 10px;
    background: var(--toast);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-toast);
    font-weight: 550;
    max-width: 520px;
  }
  .toast.error {
    border-color: var(--danger-line);
    color: var(--danger-text);
  }
  button {
    color: var(--accent);
    font-weight: 650;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  /* The full width. At the bottom, so that they do not cover the top bar or the bar of the reader. */
  @media (max-width: 760px) {
    .toasts {
      left: calc(10px + env(safe-area-inset-left, 0px));
      right: calc(10px + env(safe-area-inset-right, 0px));
      bottom: calc(14px + env(safe-area-inset-bottom, 0px));
      transform: none;
    }
    .toast {
      max-width: 100%;
      overflow-wrap: anywhere;
    }
    button {
      flex: none;
    }
  }
  /* Above the buttons that turn a page. */
  :global(body:has(.pager)) .toasts {
    bottom: calc(60px + env(safe-area-inset-bottom, 0px));
  }
  /* Above the buttons of the daily review, which take more rows in a narrow window. */
  :global(body:has(.review-buttons)) .toasts {
    bottom: calc(92px + env(safe-area-inset-bottom, 0px));
  }
  @media (max-width: 1050px) {
    :global(body:has(.review-buttons)) .toasts {
      bottom: calc(130px + env(safe-area-inset-bottom, 0px));
    }
  }
  @media (max-width: 760px) {
    :global(body:has(.review-buttons)) .toasts {
      bottom: calc(196px + env(safe-area-inset-bottom, 0px));
    }
  }
  /* Above the bar of the voice, whatever else is there. */
  :global(body:has(.listen-place)) .toasts {
    margin-bottom: 52px;
  }
  /* Above the button "Highlight" of a finger selection. */
  :global(body:has(.touch-highlight)) .toasts {
    bottom: calc(68px + env(safe-area-inset-bottom, 0px));
  }
  :global(body:has(.touch-highlight.above-pager)) .toasts {
    bottom: calc(116px + env(safe-area-inset-bottom, 0px));
  }
</style>
