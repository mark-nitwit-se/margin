import { servedByServer } from './api';
import { connection } from './connection.svelte';

/**
 * Registers the service worker (`src/sw.js`), which lets the web app start without a connection. Not in the desktop app, which
 * has its files with it, and not in the dev server. A browser has service workers only with https and on localhost.
 */

/** Looks for a new version when the user comes back, but not more often than this. */
const LOOK_EVERY = 15 * 60_000;
/** The files of the PDF viewer wait this long after a start or after a PDF opens, so that what the user sees comes first. */
const VIEWER_AFTER = 5000;

const ask = (worker: ServiceWorker, question: string) =>
  new Promise<unknown>((answer) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = (e) => answer(e.data);
    worker.postMessage(question, [channel.port2]);
  });

class Worker {
  /** A new version is here and waits. */
  updateReady = $state(false);
  readonly supported = servedByServer && 'serviceWorker' in navigator;
  /** The page has a plain http address, and the browser has no workers there. */
  readonly insecure = servedByServer && !isSecureContext;
  private registration: ServiceWorkerRegistration | null = null;
  private lastLook = Date.now();
  private reloading = false;

  async register() {
    if (!this.supported) return;
    try {
      const registration = await navigator.serviceWorker.register('/sw.js', { updateViaCache: 'none' });
      this.registration = registration;
      const watch = () => {
        const worker = registration.installing;
        worker?.addEventListener('statechange', () => worker.state === 'installed' && this.waits());
      };
      registration.addEventListener('updatefound', watch);
      watch();
      this.waits();
      // Something can have deleted its cache while it goes on. It looks, and brings what is missing.
      registration.active?.postMessage('look');
      navigator.serviceWorker.addEventListener('controllerchange', () => (this.reloading ? location.reload() : this.fillViewer(VIEWER_AFTER)));
      navigator.serviceWorker.ready.then(() => this.fillViewer(VIEWER_AFTER));
      const look = () => {
        if (document.hidden || Date.now() - this.lastLook < LOOK_EVERY) return;
        this.lastLook = Date.now();
        registration.update().catch(() => {});
        this.fillViewer();
      };
      document.addEventListener('visibilitychange', look);
      window.addEventListener('focus', look);
      setInterval(look, LOOK_EVERY);
    } catch {
      // Without the worker, everything works as long as there is a connection.
    }
  }

  /** A worker that waits is either for a newer version than this page, or for this one: the page came from the server. */
  private async waits() {
    const waiting = this.registration?.waiting;
    if (!waiting || !navigator.serviceWorker.controller) return;
    const version = await ask(waiting, 'version');
    if (version === document.querySelector<HTMLMetaElement>('meta[name="margin-build"]')?.content) waiting.postMessage('take over');
    else this.updateReady = true;
  }

  /** Brings what is missing of the app and of the PDF viewer (pdf.js), so that both work without a connection. */
  private fillViewer(wait = 0) {
    setTimeout(() => connection.away || this.registration?.active?.postMessage('viewer'), wait);
  }

  /** If the PDF viewer can start now. Offline, all of its files have to be on this device. While a server is only slow, it tries. */
  async hasViewer(): Promise<boolean> {
    if (!connection.offline) {
      this.fillViewer(VIEWER_AFTER);
      return true;
    }
    const worker = this.supported ? navigator.serviceWorker.controller : null;
    // Without a worker, or with an old one that does not know the question, the viewer has to try.
    const has = !worker || (await Promise.race([ask(worker, 'viewer?'), new Promise((go) => setTimeout(go, 2000))])) !== false;
    // The connection can be there again by now.
    return has || !connection.offline;
  }

  /** Changes to the new version. */
  reload() {
    this.reloading = true;
    const waiting = this.registration?.waiting;
    // Another tab can have done it already.
    if (waiting) waiting.postMessage('take over');
    else location.reload();
  }
}

export const worker = new Worker();
