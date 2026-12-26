import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { compileFilter, NeedsServer, QueryError } from '../src/lib/filter.ts';

const cases = JSON.parse(readFileSync(new URL('../../server/src/filter_cases.json', import.meta.url), 'utf8'));
const now = Date.now();
const documents = cases.documents.map(({ saved, ...d }) => {
  const at = new Date(now - (saved === 'old' ? 60 * 86_400_000 : 0)).toISOString();
  return { ...d, saved_at: at, updated_at: at };
});

test('the same documents as on the server', () => {
  for (const [query, expected] of cases.queries) {
    assert.equal(documents.filter(compileFilter(query, now)).map((d) => d.id).join(''), expected, query);
  }
});

test('the same errors as on the server', () => {
  for (const [query, message] of cases.errors) {
    assert.throws(() => compileFilter(query), (e) => e instanceof QueryError && (assert.equal(e.message, message, query), true), query);
  }
});

test('what the copy does not have needs a connection', () => {
  for (const [query] of cases.queries_for_the_server_only) assert.throws(() => compileFilter(query), NeedsServer, query);
});

test('long and deep queries, as on the server', () => {
  const text = ([start, times, middle, end]) => start.repeat(times) + middle + end.repeat(times);
  for (const c of cases.repeated) assert.equal(documents.filter(compileFilter(text(c), now)).map((d) => d.id).join(''), c[4], c.join(' '));
  const refused = (query, message, longest) => assert.throws(() => compileFilter(query, now, longest), (e) => e instanceof QueryError && (assert.equal(e.message, message), true));
  for (const c of cases.repeated_errors) refused(text(c), c[4]);
  // The rule for the depth holds alone.
  for (const start of ['(', 'NOT ', 'NOT (', 'tag:a (']) refused(start.repeat(100_000), 'The query is nested too deeply.', Infinity);
});
