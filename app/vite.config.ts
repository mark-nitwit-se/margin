import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createHash } from 'node:crypto';
import { cpSync, createReadStream, existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, normalize, relative, resolve } from 'node:path';
import { createRequire } from 'node:module';

/**
 * pdf.js loads font data, character maps, decoders and colour profiles at run time.
 * The app must work offline, so they are served from the app itself under /pdfjs/.
 */
function pdfjsAssets(): Plugin {
  const root = dirname(createRequire(import.meta.url).resolve('pdfjs-dist/package.json'));
  const dirs = ['cmaps', 'standard_fonts', 'wasm', 'iccs'];
  let outDir = 'dist';
  return {
    name: 'margin-pdfjs-assets',
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir);
    },
    configureServer(server) {
      server.middlewares.use('/pdfjs', (req, res, next) => {
        const rel = normalize(decodeURIComponent((req.url ?? '').split('?')[0])).replace(/^([/\\])+/, '');
        const file = join(root, rel);
        if (!dirs.some((d) => rel.startsWith(d + '/')) || !existsSync(file) || !statSync(file).isFile()) return next();
        createReadStream(file).pipe(res);
      });
    },
    writeBundle() {
      for (const d of dirs) cpSync(join(root, d), join(outDir, 'pdfjs', d), { recursive: true });
    },
  };
}

/**
 * Writes the service worker, `src/sw.js` with `src/swparts.js` in it, with the list of the files of the app and a version, which is the hash of these
 * files. The page gets the same version. Each file has its hash. pdf.js has a list of its own, and the names of its data
 * do not change with their content. It is more than 200 files and 5 MB, so the worker fetches it later and piece by piece.
 */
function serviceWorker(): Plugin {
  let root = '';
  let outDir = 'dist';
  return {
    name: 'margin-service-worker',
    apply: 'build',
    configResolved(config) {
      root = config.root;
      outDir = resolve(config.root, config.build.outDir);
    },
    writeBundle(_, bundle) {
      const source = (name: string) => readFileSync(join(root, 'src', name), 'utf8');
      const inWorker = source('swparts.js').replace('export function appWorker', 'function appWorker');
      const worker = source('sw.js').replace('/* __PARTS__ */', () => inWorker);
      const files = readdirSync(outDir, { recursive: true, withFileTypes: true })
        .filter((f) => f.isFile())
        .map((f) => relative(outDir, join(f.parentPath, f.name)).replaceAll('\\', '/'))
        .filter((f) => !f.split('/').pop()!.startsWith('.') && !f.endsWith('.map') && f !== 'sw.js')
        .sort();
      const parts = Object.values(bundle).filter((f) => (f.type === 'chunk' ? f.moduleIds.length && f.moduleIds.every((id) => id.includes('/pdfjs-dist/')) : f.fileName.includes('pdf.worker')));
      if (parts.length !== 2) throw new Error('The two files of pdf.js are not where the service worker expects them.');
      const isViewer = (f: string) => f.startsWith('pdfjs/') || parts.some((p) => p.fileName === f);
      const hash = createHash('sha256').update(worker);
      for (const f of files) hash.update(f).update(readFileSync(join(outDir, f)));
      const version = hash.digest('hex').slice(0, 16);
      const page = join(outDir, 'index.html');
      writeFileSync(page, readFileSync(page, 'utf8').replace('__BUILD__', version));
      const list = (some: string[]) => JSON.stringify(some.map((f) => [f === 'index.html' ? '/' : `/${f}`, createHash('sha256').update(readFileSync(join(outDir, f))).digest('hex')]));
      writeFileSync(join(outDir, 'sw.js'), worker.replace('__BUILD__', version).replace('__FILES__', list(files.filter((f) => !isViewer(f)))).replace('__VIEWER__', list(files.filter(isViewer))));
    },
  };
}

export default defineConfig({
  plugins: [svelte(), pdfjsAssets(), serviceWorker()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
});
