/**
 * The service worker: it lets the web app start without a connection. It has the files of one version of the app, and
 * nothing else goes in its cache later. The library is not here but in IndexedDB (`src/lib/local.ts`). The build
 * (`vite.config.ts`) puts in the version and the list of files.
 */
const VERSION = '__BUILD__';
const FILES = __FILES__;
const PREFIX = 'margin-app-';
const CACHE = PREFIX + VERSION;
/** How long a start waits for the server before it takes the page from the cache. */
const PATIENCE = 1500;

self.addEventListener('install', (event) => event.waitUntil(install()));

/** All files or none: if one is missing or wrong, this version is not installed, and the one before stays. */
async function install() {
  // The worker that runs now can use a cache of the same version. That one stays, whatever happens here.
  const there = await caches.has(CACHE);
  const cache = await caches.open(CACHE);
  try {
    await Promise.all(
      FILES.map(async (path) => {
        const res = await fetch(path, { cache: 'reload' });
        const isPage = (res.headers.get('Content-Type') ?? '').includes('text/html');
        // The server answers with the page for a file that it does not have.
        if (!res.ok || res.redirected || isPage !== (path === '/')) throw new Error(`${path} did not come`);
        // The server can have changed to another version in between.
        if (isPage && !(await res.clone().text()).includes(VERSION)) throw new Error('The page is of another version');
        await cache.put(path, res);
      }),
    );
  } catch (e) {
    if (!there) await caches.delete(CACHE);
    throw e;
  }
}

self.addEventListener('activate', (event) => event.waitUntil(cleanUp()));

async function cleanUp() {
  for (const name of await caches.keys()) if (name.startsWith(PREFIX) && name !== CACHE) await caches.delete(name);
}

self.addEventListener('message', (event) => {
  if (event.data === 'version') event.ports[0].postMessage(VERSION);
  if (event.data === 'take over') self.skipWaiting();
});

self.addEventListener('fetch', (event) => {
  const { request } = event;
  const url = new URL(request.url);
  // Everything about the library goes to the server without a look at it here.
  if (request.method !== 'GET' || url.origin !== self.location.origin || /^\/api(\/|$)/.test(url.pathname) || request.headers.has('Authorization')) return;
  if (request.mode === 'navigate') event.respondWith(page(event));
  // The names of these files change with their content, except for the icons and the manifest.
  else if (url.pathname !== '/' && FILES.includes(url.pathname)) event.respondWith(file(request, url.pathname));
});

/**
 * The server first, so that the page always fits the version of the server. The cache only if it says nothing. An error from
 * 500 on is the page of a proxy in front of a server that is off: Margin has none for this.
 */
async function page(event) {
  const cached = async () => (await caches.open(CACHE)).match('/');
  const network = fetch(event.request).then(async (res) => (res.status >= 500 && (await cached())) || res);
  const late = new Promise((go) => setTimeout(go, PATIENCE)).then(cached);
  // An error page of the browser is better than nothing if the cache is gone.
  return Promise.race([network, late.then((res) => res ?? network)]).catch(async () => (await cached()) ?? network);
}

async function file(request, path) {
  return (await (await caches.open(CACHE)).match(path)) ?? fetch(request);
}
