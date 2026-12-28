/**
 * The dialogs that are open, the last one on top. `Dialog.svelte` puts each dialog in and takes it out, so no code has to know which
 * dialogs there are. Only the top one gets the keys. No browser code, so `node --test` runs it.
 */

/** What can have the focus: an element, for the app. */
export interface Place {
  focus(options?: { preventScroll?: boolean }): void;
}

export interface Modal {
  /** The user wants out: one step back, or closed. Nothing while a request runs whose error the dialog must show. */
  escape(): void;
  /** The place that it belongs to goes away, so it closes whatever it does. */
  close(): void;
  /** Gives the focus back to where it was in the dialog. */
  focus(): void;
}

export interface ModalsHost {
  show(open: readonly Modal[]): void;
  /** Nothing has the focus, so it can go back to where it was. */
  isFree(): boolean;
}

export class Modals {
  private readonly host: ModalsHost;
  private open: readonly Modal[] = [];
  /** What had the focus before the first dialog. */
  private from: Place | null = null;
  private giveBack: ReturnType<typeof setTimeout> | undefined;

  constructor(host: ModalsHost) {
    this.host = host;
  }

  get top(): Modal | undefined {
    return this.open.at(-1);
  }

  /** `from`: what has the focus now, or null if it should not come back. */
  enter(modal: Modal, from: Place | null) {
    // One that takes the place of another, as after a command of the palette, gives the focus back to where that one had it from.
    if (!this.open.length && this.giveBack === undefined) this.from = from;
    this.stopGiving();
    this.set([...this.open, modal]);
  }

  leave(modal: Modal) {
    const wasTop = this.top === modal;
    this.set(this.open.filter((m) => m !== modal));
    if (!wasTop) return;
    this.stopGiving();
    // Later, because what is behind cannot have the focus yet, and because `App.svelte` takes it from a button after a click.
    this.giveBack = setTimeout(() => {
      this.giveBack = undefined;
      const [top, from] = [this.top, this.from];
      if (!top) this.from = null;
      if (!this.host.isFree()) return;
      if (top) top.focus();
      // The user can have scrolled away from it, and the page must stay where it is.
      else from?.focus({ preventScroll: true });
    });
  }

  closeAll() {
    for (const modal of [...this.open].reverse()) modal.close();
  }

  private stopGiving() {
    clearTimeout(this.giveBack);
    this.giveBack = undefined;
  }

  private set(open: readonly Modal[]) {
    this.open = open;
    this.host.show(open);
  }
}
