import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { markdownTag, notebookMarkdown } from '../src/lib/highlight.ts';

test('tags in Markdown, as on the server', () => {
  const cases = JSON.parse(readFileSync(new URL('../../server/src/markdown_tags.json', import.meta.url), 'utf8'));
  for (const [tag, expected] of cases) assert.equal(markdownTag(tag), expected, JSON.stringify(tag));
});

test('a highlight whose tags are all left out has no line for tags', () => {
  const highlight = { text: 'words', note: null, page: null, tags: ['#', '& &'] };
  assert.ok(notebookMarkdown('T', null, null, [highlight]).endsWith('> words\n\n'));
  assert.ok(notebookMarkdown('T', null, null, [{ ...highlight, tags: ['#', 'a b', 'a, b'] }]).endsWith('> words\n\n#a-b\n\n'));
});
