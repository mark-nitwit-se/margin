<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import Dialog, { dialogLife } from './Dialog.svelte';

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
    /** Stays open while the action runs, so that an error shows here and not in a toast. */
    hold?: boolean;
    /** An error keeps the dialog open and shows its message. */
    onconfirm: () => Promise<unknown>;
    onclose: () => void;
    children: Snippet;
  } = $props();

  let text = $state('');
  let busy = $state(false);
  let error = $state('');
  let box = $state<HTMLElement>();
  const life = dialogLife((e) => (error = e.message));
  const ready = $derived(!typed || text.trim().toLowerCase() === typed.toLowerCase());

  onMount(() => (box?.querySelector('input') ?? box?.querySelector<HTMLElement>('.cancel'))?.focus());

  async function submit(e: Event) {
    e.preventDefault();
    if (!ready || busy) return;
    busy = true;
    error = '';
    try {
      await onconfirm();
      if (!life.gone) onclose();
    } catch (err) {
      life.failed(err);
    } finally {
      busy = false;
    }
  }
</script>

<Dialog label={title} name="confirm" busy={hold && busy} {onclose} onsubmit={submit} bind:box>
  <h2>{title}</h2>
  {@render children()}
  {#if typed}
    <label>
      <span>Type <b>{typed}</b> to continue.</span>
      <input class="input" bind:value={text} autocomplete="off" spellcheck="false" autocapitalize="off" />
    </label>
  {/if}
  {#if error}<div class="err" role="alert">{error}</div>{/if}
  <div class="dialog-buttons">
    <button type="button" class="btn cancel" disabled={hold && busy} onclick={onclose}>Cancel</button>
    <button class={['btn', danger ? 'destroy' : 'primary']} disabled={!ready || busy}>{busy ? 'One moment…' : action}</button>
  </div>
</Dialog>

<style>
  :global(.dialog.confirm) {
    width: min(460px, calc(100vw - 40px));
    padding: 20px;
    display: grid;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  :global(.dialog.confirm p) {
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
</style>
