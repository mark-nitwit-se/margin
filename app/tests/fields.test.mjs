import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { FIELDS } from '../src/lib/fields.ts';

// The test of the server compares the same file with what its handlers answer, and the compiler compares `FIELDS` with the types.
test('the types have the fields that the server sends', () => {
  const server = JSON.parse(readFileSync(new URL('../../server/src/row_fields.json', import.meta.url), 'utf8'));
  const expected = Object.fromEntries(Object.entries(server).map(([kind, rows]) => [kind, Object.fromEntries(Object.entries(rows).flatMap(([when, names]) => names.map((name) => [name, when])))]));
  assert.deepEqual(FIELDS, expected);
});
