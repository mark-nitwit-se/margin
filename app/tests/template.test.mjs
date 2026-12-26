import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { notebookMarkdown } from '../src/lib/highlight.ts';
import { BUILT_IN_TEMPLATE, isBlank, MAX_TEMPLATE, notebook, notebookFromTemplate, templateProblem } from '../src/lib/template.ts';

// The server has the same cases (`notebook/src/lib.rs`).
const cases = JSON.parse(readFileSync(new URL('../../notebook/src/template_cases.json', import.meta.url), 'utf8'));
const TIME = '2026-01-05T23:30:00.000Z';
const document = (d = {}) => ({ title: 'T', author: null, url: null, site_name: null, note: null, tags: [], published_at: null, saved_at: TIME, ...d });
const highlight = (h) => ({ note: null, tags: [], color: 'yellow', created_at: TIME, ...h });

test('the cases that the server has too', () => {
  assert.ok(cases.length >= 25);
  for (const c of cases) {
    assert.equal(isBlank(c.template), c.blank === true, c.name);
    const problem = templateProblem(c.template);
    assert.deepEqual(problem && [problem.line, problem.position, problem.message], c.problem ?? null, c.name);
    const [d, highlights] = [document(c.document), (c.highlights ?? []).map(highlight)];
    const built_in = notebookMarkdown(d.title, d.url, d.note, highlights);
    if (c.problem) {
      assert.deepEqual(notebook(c.template, d, highlights), { text: built_in, failed: true }, c.name);
      continue;
    }
    assert.equal(notebookFromTemplate(c.template, d, highlights, c.limit), c.output, c.name);
    if (c.built_in) assert.equal(built_in, c.output, c.name);
    if (c.blank) assert.deepEqual(notebook(c.template, d, highlights), { text: built_in, failed: false }, c.name);
    if (!c.blank && c.limit === undefined) assert.deepEqual(notebook(c.template, d, highlights), { text: c.output, failed: false }, c.name);
  }
});

test('the template to start with is the built-in format', () => {
  const c = cases.find((x) => x.built_in);
  assert.equal(c.template, BUILT_IN_TEMPLATE);
});

test('no template, one that is too long, and one that makes too much', () => {
  const d = document({ url: 'https://a.test/', note: 'n' });
  const highlights = [highlight({ text: 'One', note: 'x'.repeat(6000), tags: ['a'] })];
  const text = notebookMarkdown(d.title, d.url, d.note, highlights);
  for (const none of ['', ' \n']) assert.deepEqual(notebook(none, d, highlights), { text, failed: false });
  assert.equal(templateProblem('a'.repeat(MAX_TEMPLATE)), null);
  assert.equal(templateProblem('😀'.repeat(MAX_TEMPLATE / 2)), null);
  assert.equal(templateProblem('a'.repeat(MAX_TEMPLATE + 1)).message, 'The template is longer than 8000 characters.');
  assert.deepEqual(notebook('a'.repeat(MAX_TEMPLATE + 1), d, highlights), { text, failed: true });
  assert.deepEqual(notebook(`{{#highlights}}${'{{note}}'.repeat(400)}{{/highlights}}`, d, highlights), { text, failed: true });
});

test('a heavy template ends soon', () => {
  const started = performance.now();
  const many = Array.from({ length: 10_000 }, (_, i) => highlight({ text: `words ${i}` }));
  assert.equal(notebookFromTemplate('{{#highlights}}{{/highlights}}'.repeat(266), document(), many), '');
  assert.equal(notebookFromTemplate(`{{#highlights}}${'{{quote}}'.repeat(880)}{{/highlights}}`, document(), many), null);
  assert.equal(notebookFromTemplate(`${'{{^url}}'.repeat(490)}x${'{{/url}}'.repeat(490)}`, document(), []), 'x');
  assert.ok(performance.now() - started < 5000);
});
