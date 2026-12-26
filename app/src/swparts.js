/**
 * What the service worker (`sw.js`) does. The build puts this file in the worker, because not every browser can import modules
 * there. It gets all that belongs to a browser as arguments, so that `node --test` can run it.
 *
 * There are two caches. The app itself (`files`) is a few files, installed all or nothing. pdf.js (`viewer`) is many files, and
 * a weak connection or a proxy that limits requests must not stop a new version of the app because of them. So they come after
 * the start, a few at a time, and it can take several starts.
 *
 * The first rule: whatever fails in here, a request goes to the server, as if there was no worker. A browser can lose or
 * refuse its caches at any time.
 *
 * @param {{ version: string, files: [string, string][], viewer: [string, string][], caches: CacheStorage, fetch: typeof fetch,
 *   digest: (bytes: ArrayBuffer) => Promise<ArrayBuffer>, wait: (ms: number) => Promise<void> }} browser `files` and `viewer`
 *   have the path of each file with the SHA-256 of its content.
 */
export function appWorker({ version, files, viewer, caches, fetch, digest, wait }) {
  const PREFIX = 'margin-app-';
  const CACHE = PREFIX + version;
  /** The same for all versions: an entry has the hash in its address, so a file that did not change stays. */
  const VIEWER_CACHE = 'margin-viewer';
  /** How long a start waits for the server before it takes the page from the cache, and a file for the cache before it asks the server. */
  const PATIENCE = 1500;
  /** With no answer of the server, the cache is the only hope, but not for ever. */
  const LAST_HOPE = 10_000;
  /** How many files come at the same time. */
  const TOGETHER = 6;
  /** After so many failures, the rest of pdf.js waits for the next time. */
  const FAILURES = 3;
  const shell = new Map(files);
  const viewers = new Map(viewer);

  /** Runs `work` for each of the list, a few at a time. The first error ends it. */
  async function each(list, work) {
    const left = [...list];
    let failed = false;
    const run = async () => {
      while (left.length && !failed)
        await work(left.shift()).catch((e) => {
          failed = true;
          throw e;
        });
    };
    await Promise.all(Array.from({ length: TOGETHER }, run));
  }

  /** Never fails: a hash that nobody can make is that of no file. */
  const hashOf = async (bytes) => {
    try {
      return Array.from(new Uint8Array(await digest(bytes)), (b) => b.toString(16).padStart(2, '0')).join('');
    } catch {
      return '';
    }
  };

  /** The addresses in a cache, without making it. */
  async function keysOf(name) {
    if (!(await caches.has(name))) return new Set();
    return new Set((await (await caches.open(name)).keys()).map(({ url }) => new URL(url)).map((url) => url.pathname + url.search));
  }

  // -------------------------------------------------------------- the app itself

  /**
   * Brings what is missing of the app. Nothing is stored before all of it is here. The page is stored last, so that a cache that
   * is not complete has none.
   */
  async function fillShell() {
    const have = await keysOf(CACHE);
    const missing = files.map(([path]) => path).filter((path) => !have.has(path));
    if (!missing.length) return;
    const others = (await caches.keys()).filter((name) => name.startsWith(PREFIX) && name !== CACHE);
    /** The names in `assets` change with their content, so one from another version is the same file. */
    const before = async (path) => {
      for (const name of path.startsWith('/assets/') ? others : []) {
        const res = await cached(name, path);
        if (res && (await hashOf(await res.clone().arrayBuffer())) === shell.get(path)) return res;
      }
    };
    const came = new Map();
    await each(missing, async (path) => {
      const old = await before(path).catch(() => undefined);
      if (old) return void came.set(path, old);
      const res = await fetch(path, { cache: 'reload' });
      const isPage = (res.headers.get('Content-Type') ?? '').includes('text/html');
      // The server answers with the page for a file that it does not have.
      if (!res.ok || res.redirected || isPage !== (path === '/')) throw new Error(`${path} did not come`);
      const body = await res.arrayBuffer();
      // The server can have changed to another version in between.
      if (isPage && !new TextDecoder().decode(body).includes(version)) throw new Error('The page is of another version');
      came.set(path, new Response(body, { headers: { 'Content-Type': res.headers.get('Content-Type') ?? '' } }));
    });
    const cache = await caches.open(CACHE);
    for (const path of missing.sort((a, b) => Number(a === '/') - Number(b === '/'))) await cache.put(path, came.get(path));
  }

  /** All files or none: if one is missing or wrong, this version is not installed, and the one before stays. */
  async function install() {
    // The worker that runs now can use a cache of the same version. That one stays, whatever happens here.
    const there = await caches.has(CACHE);
    try {
      await fillShell();
    } catch (e) {
      if (!there) await caches.delete(CACHE);
      throw e;
    }
  }

  let repairing = null;
  /** Something can delete the cache while the worker goes on. Then the app could not start without a connection until the next version. Never fails. */
  const repair = () => (repairing ??= fillShell().catch(() => {}).finally(() => (repairing = null)));

  /** Deletes the versions before. */
  async function cleanUp() {
    for (const name of await caches.keys()) if (name.startsWith(PREFIX) && name !== CACHE) await caches.delete(name);
  }

  // -------------------------------------------------------------- pdf.js

  const viewerKey = (path) => `${path}?${viewers.get(path)}`;
  /** One whose content is not that of the build. No other version takes it over. */
  const changedKey = (path) => `${viewerKey(path)}-${version}`;

  /** The files of pdf.js in the cache that this version does not use, and those of this version that are not in the cache. */
  async function lookAtViewer() {
    const old = await keysOf(VIEWER_CACHE);
    const missing = [...viewers.keys()].filter((path) => {
      const [same, changed] = [old.delete(viewerKey(path)), old.delete(changedKey(path))];
      return !same && !changed;
    });
    return { old, missing };
  }

  let filling = null;
  /** Brings what is missing of pdf.js. What does not come waits for the next time. Never fails. */
  const fillViewer = () => (filling ??= bringViewer().catch(() => {}).finally(() => (filling = null)));

  async function bringViewer() {
    const { old, missing } = await lookAtViewer();
    if (!missing.length && !old.size) return;
    const cache = await caches.open(VIEWER_CACHE);
    let failures = 0;
    const bring = async (path) => {
      // The browser may ask if what it has is still right.
      const res = await fetch(path, { cache: path.startsWith('/pdfjs/') ? 'no-cache' : 'default' });
      const type = res.headers.get('Content-Type') ?? '';
      // The page in the place of a file that the server does not have, or the login page of a proxy.
      if (res.status !== 200 || res.redirected || type.includes('text/html')) throw new Error(`${path} did not come`);
      const bytes = await res.arrayBuffer();
      // Some proxies change JavaScript on its way. It comes from our own server and works online, so it is good enough here.
      const same = (await hashOf(bytes)) === viewers.get(path);
      await cache.put(same ? viewerKey(path) : changedKey(path), new Response(bytes, { headers: { 'Content-Type': type } }));
    };
    await each(missing, (path) =>
      bring(path).catch((e) => {
        if (++failures === FAILURES) throw e;
      }),
    );
    // Those of the version before.
    if (!failures) for (const key of old) await cache.delete(key);
  }

  /** If all of pdf.js is here. Null if the browser does not say. */
  const hasViewer = () => lookAtViewer().then(({ missing }) => !missing.length, () => null);

  // -------------------------------------------------------------- answers

  /** What a cache has, or undefined. Never fails, and never makes a cache. It can take for ever. */
  async function cached(cacheName, key) {
    try {
      return await caches.match(key, { cacheName });
    } catch {
      return undefined;
    }
  }

  const keptViewer = async (path) => (await cached(VIEWER_CACHE, viewerKey(path))) ?? cached(VIEWER_CACHE, changedKey(path));

  /**
   * The answer to a request of the page, or null if it is not for the worker. If it rejects, the server did not answer and the
   * cache has nothing.
   */
  function answer(request, origin) {
    const { pathname, origin: from } = new URL(request.url);
    // Everything about the library goes to the server without a look at it here. So does the page of a public link (`/s/`):
    // the app is no answer to it, also not when the server is away.
    if (request.method !== 'GET' || from !== origin || /^\/(api|s)(\/|$)/.test(pathname) || request.headers.has('Authorization')) return null;
    let res;
    if (request.mode === 'navigate') res = serverFirst(request, () => cached(CACHE, '/'));
    // The data of pdf.js has the same names in each version.
    else if (viewers.has(pathname)) res = (pathname.startsWith('/pdfjs/') ? serverFirst : cacheFirst)(request, () => keptViewer(pathname));
    // The names of these files change with their content, except for the icons and the manifest.
    else if (pathname !== '/' && shell.has(pathname)) res = cacheFirst(request, () => cached(CACHE, pathname));
    else return null;
    // For a mistake in here that nobody thought of.
    return res.catch(() => fetch(request));
  }

  /**
   * The server first, so that the page (or a file of pdf.js) always fits the version of the server. The cache only if it says
   * nothing. An error from 500 on is the page of a proxy in front of a server that is off: Margin has none for this.
   */
  async function serverFirst(request, look) {
    let looking;
    // Asked once, because an answer can be read only once.
    const kept = () => (looking ??= look());
    const soon = () => Promise.race([kept(), wait(LAST_HOPE)]);
    const network = fetch(request);
    const good = network.then(async (res) => (res.status >= 500 && (await soon())) || res);
    const late = wait(PATIENCE).then(kept).then((res) => res ?? good);
    try {
      return await Promise.race([good, late]);
    } catch {
      // An error page of the browser is better than nothing if the cache has nothing.
      return (await soon()) ?? network;
    }
  }

  async function cacheFirst(request, look) {
    const kept = look();
    const res = await Promise.race([kept, wait(PATIENCE)]);
    if (res) return res;
    try {
      return await fetch(request);
    } catch (e) {
      const last = await Promise.race([kept, wait(LAST_HOPE)]);
      if (last) return last;
      throw e;
    }
  }

  return { install, repair, cleanUp, fillViewer, hasViewer, answer };
}
