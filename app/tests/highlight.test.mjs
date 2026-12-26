import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { byPosition, markdownTag, notebookMarkdown } from '../src/lib/highlight.ts';

test('tags in Markdown, as on the server', () => {
  const cases = JSON.parse(readFileSync(new URL('../../server/src/markdown_tags.json', import.meta.url), 'utf8'));
  for (const [tag, expected] of cases) assert.equal(markdownTag(tag), expected, JSON.stringify(tag));
});

test('a highlight whose tags are all left out has no line for tags', () => {
  const highlight = { text: 'words', note: null, page: null, tags: ['#', '& &'] };
  assert.ok(notebookMarkdown('T', null, null, [highlight]).endsWith('> words\n\n'));
  assert.ok(notebookMarkdown('T', null, null, [{ ...highlight, tags: ['#', 'a b', 'a, b'] }]).endsWith('> words\n\n#a-b\n\n'));
});

test('highlights of the pages and of the text of a PDF, in the order of the server', () => {
  // The same case is in `pdf_files_tests.rs`.
  const list = [['t3', 900, null, 3], ['p2', 50, 2, null], ['t2', 10, null, 2], ['t?', 5, null, null], ['p1', 70, 1, null], ['p2b', 60, 2, null]].map(([text, start_offset, page, text_page]) => ({ text, start_offset, page, text_page, note: null, tags: [] }));
  assert.deepEqual([...list].sort(byPosition).map((h) => h.text), ['t?', 'p1', 'p2', 'p2b', 't2', 't3']);
  assert.ok(notebookMarkdown('T', null, null, [list[0]]).endsWith('> t3 (p. 3)\n\n'));
});
