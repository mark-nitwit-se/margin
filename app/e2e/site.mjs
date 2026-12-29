/** What the tests save: a small site, and a PDF. It uses no package, because `docker/test-image.mjs` runs without them. */
import { once } from 'node:events';
import { createServer } from 'node:http';

const paragraph = (name, n) => `<p>Paragraph ${n} of the ${name}. The boats leave before the sun is up, and the quiet harbour waits for them until the evening. Nobody counts the hours here.</p>`;
const page = (title, name) =>
  `<!doctype html><html lang="en"><head><title>${title}</title><meta name="author" content="Ann Writer"></head><body><article><h1>${title}</h1>${Array.from({ length: 40 }, (_, i) => paragraph(name, i + 1)).join('\n')}</article></body></html>`;

const FEED = (address) => `<rss version="2.0"><channel><title>Harbour news</title><link>${address}/</link><description>D</description>
  ${[1, 2, 3].map((n) => `<item><title>News ${n}</title><link>${address}/news/${n}</link><description>Short text of news ${n}.</description><pubDate>Thu, 0${n} Jan 2026 10:00:00 GMT</pubDate></item>`).join('')}</channel></rss>`;

/** A site with two articles, one that has more text the second time, and a feed. */
export async function startSite() {
  let visits = 0;
  const site = createServer((req, res) => {
    const answer = {
      '/harbour': ['text/html', page('The quiet harbour', 'harbour')],
      '/lighthouse': ['text/html', page('The old lighthouse', 'lighthouse')],
      '/longer': ['text/html', () => page(visits++ ? 'The longer story' : 'The story', 'harbour').replace('<p>', visits > 1 ? '<p>This was not there before, and the quiet harbour is in it too. It is one more paragraph at the beginning of the story.</p><p>' : '<p>')],
      '/feed.xml': ['application/rss+xml', FEED(`http://${req.headers.host}`)],
    }[req.url];
    res.writeHead(answer ? 200 : 404, { 'Content-Type': `${answer?.[0] ?? 'text/plain'}; charset=utf-8` }).end(typeof answer?.[1] === 'function' ? answer[1]() : (answer?.[1] ?? 'not found'));
  });
  site.listen(0, '127.0.0.1');
  await once(site, 'listening');
  return {
    url: `http://127.0.0.1:${site.address().port}`,
    async close() {
      site.closeAllConnections();
      site.close();
      await once(site, 'close');
    },
  };
}

/** A PDF of one page with these lines. */
export function smallPdf(title, lines) {
  const text = (s) => s.replace(/[\\()]/g, '\\$&');
  const content = `BT /F1 20 Tf 72 720 Td (${text(title)}) Tj /F1 12 Tf 0 -40 Td 16 TL ${lines.map((l) => `(${text(l)}) Tj T*`).join(' ')} ET`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>',
    `<< /Title (${text(title)}) >>`,
  ];
  let file = '%PDF-1.4\n';
  const starts = objects.map((o, i) => {
    const at = file.length;
    file += `${i + 1} 0 obj\n${o}\nendobj\n`;
    return at;
  });
  const table = file.length;
  file += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${starts.map((s) => `${String(s).padStart(10, '0')} 00000 n \n`).join('')}`;
  return Buffer.from(`${file}trailer\n<< /Size ${objects.length + 1} /Root 1 0 R /Info 6 0 R >>\nstartxref\n${table}\n%%EOF\n`, 'latin1');
}
