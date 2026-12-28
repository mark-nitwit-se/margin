<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import { isPaletteKey } from '../lib/shortcuts';

  let {
    title,
    action,
    typed,
    danger = false,
    hold = false,
    onconfirm,
    onclose,
    children,
  }: {
    title: string;
    /** The text of the button. */
    action: string;
    /** The user must type this text before the button works. */
    typed?: string;
    danger?: boolean;
    /** Stays open while the action runs, so that an error has a place to show, and lets nothing open on top of it. */
    hold?: boolean;
    /** An error keeps the dialog open and shows its message. */
    onconfirm: () => Promise<unknown>;
    onclose: () => void;
    children: Snippet;
  } = $props();

  let text = $state('');
  let busy = $state(false);
  let error = $state('');
  let form: HTMLFormElement;
  const ready = $derived(!typed || text.trim().toLowerCase() === typed.toLowerCase());

  onMount(() => (form.querySelector('input') ?? form.querySelector<HTMLElement>('.cancel'))?.focus());

  const cancel = () => (hold && busy) || onclose();

  async function submit(e: Event) {
    e.preventDefault();
    if (!ready || busy) return;
    busy = true;
    error = '';
    try {
      await onconfirm();
      onclose();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onkeydowncapture={(e) => hold && isPaletteKey(e) && (e.preventDefault(), e.stopImmediatePropagation())} onkeydown={(e) => e.key === 'Escape' && cancel()} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={(e) => e.target === e.currentTarget && cancel()}>
  <!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role: the dialog is the form, so that Enter in a field sends it -->
  <form class="dialog" bind:this={form} onsubmit={submit} role="dialog" aria-modal="true" aria-label={title}>
    <h2>{title}</h2>
    {@render children()}
    {#if typed}
      <label>
        <span>Type <b>{typed}</b> to continue.</span>
        <input class="input" bind:value={text} autocomplete="off" spellcheck="false" autocapitalize="off" />
      </label>
    {/if}
    {#if error}<div class="err" role="alert">{error}</div>{/if}
    <div class="row">
      <button type="button" class="btn cancel" disabled={hold && busy} onclick={cancel}>Cancel</button>
      <button class={['btn', danger ? 'destroy' : 'primary']} disabled={!ready || busy}>{busy ? 'One moment…' : action}</button>
    </div>
  </form>
</div>

<style>
  .dialog {
    width: min(460px, calc(100vw - 40px));
    padding: 20px;
    display: grid;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  .dialog :global(p) {
    margin: 0;
    color: var(--muted);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  label {
    display: grid;
    gap: 7px;
    color: var(--muted);
  }
  b {
    color: var(--text);
    user-select: text;
    -webkit-user-select: text;
  }
  .err {
    color: var(--danger);
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .destroy {
    background: var(--danger);
    border-color: var(--danger);
    color: var(--danger-ink);
  }
  .destroy:hover:enabled {
    background: var(--danger-hover);
  }
</style>
