<script module lang="ts">
  import { onDestroy } from 'svelte';
  import { app } from '../lib/state.svelte';

  /**
   * For what comes after a request of a dialog, which can be gone by then: the user can go back in the browser while it runs, and even open
   * the next dialog of the same kind. `failed` gives the error to `show`, or to a toast. Look at `gone` before you close the dialog: its
   * properties follow the state, so they are those of the next one. Call this when the component starts.
   */
  export function dialogLife(show: (e: Error) => void) {
    let gone = false;
    onDestroy(() => (gone = true));
    return {
      get gone() {
        return gone;
      },
      failed: (e: unknown) => (gone ? app.error(e) : show(e as Error)),
    };
  }
</script>

<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import type { Modal } from '../lib/modals';

  /**
   * The shell of every dialog: the layer over the page, the box, the focus and Escape. What a dialog looks like inside is in its own
   * component, which styles the box with `:global(.dialog.<name>)`. The rules between dialogs are in `lib/modals.ts`.
   */
  let {
    label,
    name,
    top,
    busy = false,
    onclose,
    onback = onclose,
    onkey,
    onsubmit,
    box = $bindable(),
    children,
  }: {
    /** What a screen reader says. */
    label: string;
    /** The class of the box. */
    name: string;
    /** The space above it, if that is not the usual one. */
    top?: string;
    /** A request runs whose error the dialog must show, so the user cannot close it. */
    busy?: boolean;
    /** A press beside the box, and Escape without `onback`. */
    onclose: () => void;
    /** Escape, for a dialog that goes one step back first. */
    onback?: () => void;
    /** The other keys, while no dialog is on top of this one. */
    onkey?: (e: KeyboardEvent) => void;
    /** Makes the box a form, so that Enter in a field sends it. */
    onsubmit?: (e: Event) => void;
    box?: HTMLElement;
    children: Snippet;
  } = $props();

  /** What had the focus in the dialog, for when one on top of it closes. */
  let last: HTMLElement | null = null;
  // A drag that starts in a field and ends beside the box is not a press there.
  let pressedBeside = false;

  const modal: Modal = {
    escape: () => busy || onback(),
    close: () => onclose(),
    focus() {
      if (last?.isConnected) last.focus({ preventScroll: true });
      if (!box?.contains(document.activeElement)) box?.focus({ preventScroll: true });
    },
  };
  const covered = $derived(app.modals.includes(modal) && app.modals.at(-1) !== modal);

  // Now, because a field in the dialog can have the focus by the time of `open`.
  const from = document.activeElement as HTMLElement | null;
  // A button that was pressed with the mouse does not keep the focus (see `App.svelte`), so it does not get it back.
  const comesBack = !!from?.matches(':focus-visible');

  /** A dialog can be inside a screen, which is inert while the dialog is open. So the layer moves out of there. */
  function open(layer: HTMLElement) {
    return untrack(() => {
      const first = document.activeElement as HTMLElement | null;
      document.getElementById('modals')!.append(layer);
      app.openModal(modal, comesBack ? from : null);
      // The move takes the focus from a field. The component of the dialog can still give it to another one after this.
      (layer.contains(first) ? first : box)?.focus();
      return () => {
        app.closeModal(modal);
        layer.remove();
      };
    });
  }

  // The button that was pressed cannot have the focus while the request runs.
  $effect(() => {
    if (!busy && app.modals.at(-1) === modal && document.activeElement === document.body) modal.focus();
  });

  /** A file that misses the page must not open in place of the app. */
  function keepFile(e: DragEvent) {
    if (e.dataTransfer?.types.includes('Files')) e.preventDefault();
  }
</script>

<svelte:window onkeydown={(e) => app.modals.at(-1) === modal && !e.isComposing && onkey?.(e)} />

<!-- Svelte takes this element away with the component, and `open` the layer. -->
<div style:display="contents">
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="overlay"
    inert={covered}
    style:--dialog-top={top}
    {@attach open}
    onfocusin={(e) => (last = e.target as HTMLElement)}
    onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
    onclick={(e) => e.target === e.currentTarget && pressedBeside && !busy && onclose()}
    ondragover={keepFile}
    ondrop={keepFile}
  >
    <svelte:element this={onsubmit ? 'form' : 'div'} bind:this={box} class={['dialog', name]} role="dialog" aria-modal="true" aria-label={label} tabindex="-1" {onsubmit}>
      {@render children()}
    </svelte:element>
  </div>
</div>
