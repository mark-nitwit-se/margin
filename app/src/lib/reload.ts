/**
 * When the lists on the screen load again because something changed elsewhere. One change shows at once. While they keep coming,
 * for example during an import, the lists load every few seconds, because each load asks the server for much more than the sync
 * itself does. Nothing moves under the hands of the user. There is nothing of a browser here, so that `node --test` can run it.
 */

/** Two changes in a row. */
export const PAUSE = 2000;
/** While they keep coming. */
export const LONG_PAUSE = 5000;
/** How often it looks if the user is done. */
const LOOK_AGAIN = 500;

export class Reloads {
  private run: () => void;
  /** The user types, or has something open that a new list could disturb. */
  private busy: () => boolean;
  private last = -Infinity;
  private pause = PAUSE;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(run: () => void, busy: () => boolean) {
    this.run = run;
    this.busy = busy;
  }

  ask() {
    if (this.timer !== undefined) return;
    const wait = this.last + this.pause - Date.now();
    // One that has to wait is one of a row.
    this.pause = wait > 0 ? LONG_PAUSE : PAUSE;
    if (wait > 0) this.timer = setTimeout(() => this.go(), wait);
    else this.go();
  }

  /** The lists load now anyway. */
  done() {
    this.stop();
    this.last = Date.now();
  }

  stop() {
    clearTimeout(this.timer);
    this.timer = undefined;
  }

  private go() {
    this.stop();
    if (this.busy()) {
      this.timer = setTimeout(() => this.go(), LOOK_AGAIN);
      return;
    }
    this.last = Date.now();
    this.run();
  }
}
