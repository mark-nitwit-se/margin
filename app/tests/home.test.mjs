import assert from 'node:assert/strict';
import { test } from 'node:test';
import { hideSection, homeSections, moveSection } from '../src/lib/home.ts';
import { ACTIONS, resolveKeys, scopeOf } from '../src/lib/shortcuts.ts';

const keys = (sections) => sections.map((s) => s.key);
const none = { order: [], hidden: [] };

test('a new section comes after the one before it, also in an order of the user', () => {
  assert.deepEqual(keys(homeSections(none, []).shown).slice(0, 3), ['digest', 'review', 'continue']);
  const old = { order: ['library', 'digest', 'continue', 'quote', 'recent', 'feed', 'highlighted'], hidden: ['quote'] };
  assert.deepEqual(keys(homeSections(old, []).shown).slice(0, 4), ['library', 'digest', 'review', 'continue']);
});

test('a section that is turned off is nowhere, and the others move past it', () => {
  const off = ['review'];
  const { shown, hidden } = homeSections(none, [], off);
  assert.ok(!keys([...shown, ...hidden]).includes('review'));
  assert.ok(!keys(homeSections(hideSection(none, [], 'review', true), [], off).hidden).includes('review'));
  const moved = moveSection(none, [], 'continue', -1, off);
  assert.deepEqual(keys(homeSections(moved, [], off).shown).slice(0, 2), ['continue', 'digest']);
  // It keeps its place for when it comes back.
  assert.deepEqual(keys(homeSections(moved, []).shown).slice(0, 3), ['continue', 'digest', 'review']);
});

test('no default key is lost, because another action has it', () => {
  const all = resolveKeys({});
  for (const a of ACTIONS) assert.deepEqual(all.get(a.id), [...a.keys], a.id);
  assert.ok(ACTIONS.some((a) => scopeOf(a) === 'review'));
});
