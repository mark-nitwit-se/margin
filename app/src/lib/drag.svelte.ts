/** A press that moves less than this is a click. */
const THRESHOLD = 5;
/** The distance from the edge of the scrolling area where the list starts to scroll, and its speed in pixels per millisecond. */
const EDGE = 28;
const SPEED = 0.42;

/** The place of a dropped row: before or after another row. */
export interface Landing {
  id: string;
  after: boolean;
}

/**
 * Moves a row of a list with the mouse. The rows are the children of `list` with a `data-id`.
 * It uses pointer events, because the desktop app takes the drags of HTML5 for files. Touch scrolls the list instead.
 */
export class RowDrag {
  /** The row that moves. */
  id = $state<string | null>(null);
  /** Null when a drop changes nothing. */
  landing = $state.raw<Landing | null>(null);

  /** Ends all listeners of the current press. */
  private press: AbortController | undefined;

  constructor(private drop: (id: string, landing: Landing) => void) {}

  /** For `onpointerdown` of a row. */
  start(e: PointerEvent, id: string) {
    const list = (e.currentTarget as HTMLElement).parentElement;
    if (!list || e.button !== 0 || e.pointerType !== 'mouse') return;
    this.stop();
    const press = (this.press = new AbortController());
    const options = { signal: press.signal, capture: true };
    const scroller = list.closest('nav');
    const pointer = e.pointerId;
    const startX = e.clientX;
    const startY = e.clientY;
    let y = startY;
    let moved = false;

    const follow = () => {
      if (!this.id) return;
      const next = landingAt(list, id, y);
      if (next?.id !== this.landing?.id || next?.after !== this.landing?.after) this.landing = next;
    };
    /** Ends the press. After a drag no click comes to `App.svelte`, which takes the focus from a button. */
    const end = () => {
      this.stop();
      const focused = document.activeElement;
      if (moved && focused instanceof HTMLButtonElement) focused.blur();
    };
    let last = 0;
    const frame = (now: number) => {
      if (press.signal.aborted || !this.id) return;
      // A window that was hidden for a while must not make a jump.
      const step = last ? SPEED * Math.min(now - last, 50) : 0;
      last = now;
      if (scroller) {
        // Only as far as the list goes. The area can have more below it.
        const area = scroller.getBoundingClientRect();
        const rows = list.getBoundingClientRect();
        if (y < area.top + EDGE && rows.top < area.top + EDGE) scroller.scrollTop -= step;
        else if (y > area.bottom - EDGE && rows.bottom > area.bottom - EDGE) scroller.scrollTop += step;
      }
      // Also without a move of the pointer: the list can scroll or change under it.
      follow();
      requestAnimationFrame(frame);
    };

    addEventListener('pointermove', (e) => {
      if (e.pointerId !== pointer) return;
      // The button was released where this window did not see it, or the list is gone.
      if (!e.buttons || !list.isConnected) return end();
      y = e.clientY;
      if (!moved && Math.hypot(e.clientX - startX, y - startY) >= THRESHOLD) {
        moved = true;
        this.id = id;
        // Keeps the events coming when the pointer leaves the window.
        list.setPointerCapture(pointer);
        requestAnimationFrame(frame);
      }
      follow();
    }, options);
    addEventListener('pointerup', (e) => {
      if (e.pointerId !== pointer) return;
      y = e.clientY;
      follow();
      const landing = this.landing;
      end();
      if (moved) ignoreClick();
      if (landing) this.drop(id, landing);
    }, options);
    addEventListener('pointercancel', (e) => e.pointerId === pointer && end(), options);
    addEventListener('selectstart', (e) => e.preventDefault(), options);
    addEventListener('keydown', (e) => {
      if (e.key !== 'Escape' || !this.id) return;
      // The key must not also close the open document. The press goes on until the button is released.
      e.stopPropagation();
      e.preventDefault();
      this.id = this.landing = null;
    }, options);
  }

  /** Ends the drag without a drop. */
  stop() {
    this.press?.abort();
    this.press = undefined;
    this.id = this.landing = null;
  }
}

function landingAt(list: HTMLElement, id: string, y: number): Landing | null {
  const rows = [...list.querySelectorAll<HTMLElement>(':scope > [data-id]')];
  const from = rows.findIndex((r) => r.dataset.id === id);
  const above = rows.filter((r) => {
    const { top, height } = r.getBoundingClientRect();
    return top + height / 2 < y;
  }).length;
  if (from < 0 || above === from || above === from + 1) return null;
  const after = above > from;
  return { id: rows[after ? above - 1 : above].dataset.id!, after };
}

/** The browser makes a click of the release that ends a drag. It comes at once, so the next real click still works. */
function ignoreClick() {
  const once = new AbortController();
  addEventListener('click', (e) => {
    e.stopPropagation();
    e.preventDefault();
  }, { signal: once.signal, capture: true });
  setTimeout(() => once.abort());
}
