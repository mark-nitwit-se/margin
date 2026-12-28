import { addressOf, placeAt, placeOf, stepTo, type Place } from './address.ts';

/** What an entry of an open document knows besides its address. */
interface Entry {
  /** The address of the list under it. */
  list: string;
  /** This app made the entry from that list, so the entry before it is the list. */
  below: boolean;
}

/** How long the browser has to go back. */
const GOES_BACK = 1000;

/** The part of the window that this needs, so that a test can give another one. */
export interface Browser {
  history: Pick<History, 'state' | 'pushState' | 'replaceState' | 'back'>;
  location: Pick<Location, 'pathname' | 'search'>;
}

/** The address of the browser and its history: the only code that changes them, except for an invitation link (`openLinkInAddress`). */
export class AddressBar {
  private browser: Browser;
  /** The browser goes back because a document closed. It does that later, and until then the current entry is the one of the document. */
  private going: ReturnType<typeof setTimeout> | undefined;
  /** Where the app is by then. */
  private next: { place: Place; instead: boolean } | null = null;

  constructor(browser: Browser) {
    this.browser = browser;
  }

  /** What this app stored in the current entry. Another page of the same address can have stored something else. */
  private get entry(): Entry | null {
    const entry = this.browser.history.state?.margin;
    return typeof entry?.list === 'string' ? { list: entry.list, below: entry.below === true } : null;
  }

  /** The place that the address says, or null if it means nothing. */
  read(): Place | null {
    const { pathname, search } = this.browser.location;
    const place = placeOf(pathname, search);
    if (!place?.doc) return place;
    return { view: placeAt(this.entry?.list ?? '/')?.view ?? place.view, doc: place.doc };
  }

  /** Makes the address say where the app is. `instead`: the place before is gone, so Back must not go there. */
  write(place: Place, instead = false) {
    if (this.going !== undefined) {
      this.next = { place, instead: instead || !!this.next?.instead };
      return;
    }
    const { history } = this.browser;
    const from = this.read();
    const below = !!this.entry?.below;
    const list = addressOf(place.view);
    const same = !!from && addressOf(from.view) === list;
    const wanted = stepTo(from, place, below);
    // An open document can have another list under it now, because the one from before is not there any more.
    if (wanted === 'none' && (same || !place.doc)) return;
    const step = instead || wanted === 'none' ? 'replace' : wanted;
    if (step === 'back') {
      this.next = { place, instead: false };
      // Without an answer of the browser, the entry of the document becomes the one of the list.
      this.going = setTimeout(() => {
        if (this.next) this.next.instead = true;
        this.arrived();
      }, GOES_BACK);
      history.back();
      return;
    }
    const entry: Entry | null = place.doc ? { list, below: same && (step === 'push' ? !from.doc : below) } : null;
    try {
      history[step === 'push' ? 'pushState' : 'replaceState'](entry && { margin: entry }, '', addressOf(place.view, place.doc));
    } catch {
      // Safari allows 100 changes in 30 seconds, and a fast search can have more. The next change puts it right.
    }
  }

  /** For each `popstate`. True if it is the end of a step back that this app made, and not one of the user. */
  arrived(): boolean {
    if (this.going === undefined) return false;
    const { next } = this;
    this.forget();
    // The user can have opened something else in the meantime.
    if (next) this.write(next.place, next.instead);
    return true;
  }

  /** Forgets a step back that did not end yet, because the user went somewhere else. */
  forget() {
    clearTimeout(this.going);
    this.going = undefined;
    this.next = null;
  }

  /** After a sign-out: the current entry does not keep the place of the user. */
  clear() {
    if (this.going !== undefined) {
      // The browser still goes back, to an entry that has a place too.
      this.next = { place: { view: { kind: 'home' }, doc: null }, instead: true };
      return;
    }
    try {
      this.browser.history.replaceState(null, '', '/');
    } catch {
      // The limit of Safari again. The sign-out must go on.
    }
  }
}
