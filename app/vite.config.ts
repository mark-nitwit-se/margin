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
 * Writes the service worker, `src/sw.js`, with the list of the files of the app and a version, which is the hash of these
 * files. The page gets the same version. pdf.js (1.7 MB) is not in the list: PDFs do not open offline.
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
    writeBundle() {
      const worker = readFileSync(join(root, 'src/sw.js'), 'utf8');
      const files = readdirSync(outDir, { recursive: true, withFileTypes: true })
        .filter((f) => f.isFile())
        .map((f) => relative(outDir, join(f.parentPath, f.name)).replaceAll('\\', '/'))
        .filter((f) => !f.startsWith('pdfjs/') && !f.startsWith('assets/pdf') && !f.startsWith('.') && !f.endsWith('.map') && f !== 'sw.js')
        .sort();
      const hash = createHash('sha256').update(worker);
      for (const f of files) hash.update(f).update(readFileSync(join(outDir, f)));
      const version = hash.digest('hex').slice(0, 16);
      const page = join(outDir, 'index.html');
      writeFileSync(page, readFileSync(page, 'utf8').replace('__BUILD__', version));
      const paths = files.map((f) => (f === 'index.html' ? '/' : `/${f}`));
      writeFileSync(join(outDir, 'sw.js'), worker.replace('__BUILD__', version).replace('__FILES__', JSON.stringify(paths)));
    },
  };
}

export default defineConfig({
  plugins: [svelte(), pdfjsAssets(), serviceWorker()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
});
