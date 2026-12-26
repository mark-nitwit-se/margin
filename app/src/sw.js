/**
 * The service worker: it lets the web app start without a connection. It has the files of one version of the app, and
 * nothing else goes in its caches. The library is not here but in IndexedDB (`src/lib/local.ts`). What it does is in
 * `swparts.js`. The build (`vite.config.ts`) puts that file in the first line, and the version and the lists of files.
 */
/* __PARTS__ */
const VERSION = '__BUILD__';

const app = appWorker({
  version: VERSION,
  files: __FILES__,
  viewer: __VIEWER__,
  caches: self.caches,
  fetch: (...request) => self.fetch(...request),
  digest: (bytes) => crypto.subtle.digest('SHA-256', bytes),
  wait: (ms) => new Promise((go) => setTimeout(go, ms)),
});

self.addEventListener('install', (event) => event.waitUntil(app.install()));

self.addEventListener('activate', (event) => {
  event.waitUntil(app.cleanUp());
  // The page waits for the activation, so not for this. If the browser stops it, the message of the page starts it again.
  app.repair();
});

self.addEventListener('message', (event) => {
  if (event.data === 'version') event.ports[0].postMessage(VERSION);
  if (event.data === 'take over') self.skipWaiting();
  if (event.data === 'look') event.waitUntil(app.repair());
  if (event.data === 'viewer') event.waitUntil(app.repair().then(app.fillViewer));
  if (event.data === 'viewer?') event.waitUntil(app.hasViewer().then((has) => event.ports[0].postMessage(has)));
});

self.addEventListener('fetch', (event) => {
  const answer = app.answer(event.request, self.location.origin);
  if (answer) event.respondWith(answer);
});
