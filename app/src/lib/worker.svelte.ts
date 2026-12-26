import { servedByServer } from './api';

/**
 * Registers the service worker (`src/sw.js`), which lets the web app start without a connection. Not in the desktop app, which
 * has its files with it, and not in the dev server. A browser has service workers only with https and on localhost.
 */

/** Looks for a new version when the user comes back, but not more often than this. */
const LOOK_EVERY = 15 * 60_000;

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
      navigator.serviceWorker.addEventListener('controllerchange', () => this.reloading && location.reload());
      const look = () => {
        if (document.hidden || Date.now() - this.lastLook < LOOK_EVERY) return;
        this.lastLook = Date.now();
        registration.update().catch(() => {});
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
    const channel = new MessageChannel();
    const version = await new Promise<unknown>((answer) => {
      channel.port1.onmessage = (e) => answer(e.data);
      waiting.postMessage('version', [channel.port2]);
    });
    if (version === document.querySelector<HTMLMetaElement>('meta[name="margin-build"]')?.content) waiting.postMessage('take over');
    else this.updateReady = true;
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
