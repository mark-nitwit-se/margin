import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { KINDS, PROBLEMS } from '../src/lib/filter.ts';
import * as o from '../src/lib/organize.ts';

test('the kinds and problems are those of the server', () => {
  // The tests of the server and of the command line tool read the same lists.
  const { kinds, problems } = JSON.parse(readFileSync(new URL('../../server/src/organize_cases.json', import.meta.url), 'utf8'));
  assert.deepEqual({ kinds: KINDS, problems: PROBLEMS }, { kinds, problems });
});

test('kinds and problems have a name, also those of a newer server', () => {
  assert.equal(o.kindName('how-to'), 'How-to');
  assert.equal(o.kindName('podcast'), 'Podcast');
  assert.equal(o.problemName('captcha'), 'CAPTCHA');
  assert.equal(o.problemName('wrong-format'), 'Unreadable');
  assert.equal(o.problemName('constructor'), 'Constructor');
  assert.match(o.problemSentence('toString'), /There is a problem/);
  // None of the problems is left with the general sentence.
  for (const [id] of o.PROBLEM_NAMES) assert.doesNotMatch(o.problemSentence(id), /There is a problem/);
  assert.equal(o.languageName('sv'), 'Swedish');
  assert.equal(o.languageName('not a code'), 'not a code');
});

test('an edit has only the fields that the user changed', () => {
  const before = o.formOf({ summary: 'Old', kind: 'essay', language: 'en', problem: null, topics: ['b', 'a'] });
  assert.deepEqual(o.organizeChanges(before, { ...before, topics: ['a', 'b'] }), {});
  assert.deepEqual(o.organizeChanges(before, { ...before, summary: ' Old ' }), {});
  assert.deepEqual(o.organizeChanges(before, { summary: ' ', kind: '', language: ' SV ', problem: 'empty', topics: ['c'] }), { summary: null, kind: null, language: 'sv', problem: 'empty', topics: ['c'] });
  assert.deepEqual(o.organizeChanges(before, { ...before, topics: [] }), { topics: [] });
  assert.deepEqual(o.formOf({}), { summary: '', kind: '', language: '', problem: '', topics: [] });
});

test('an edit has the limits of the server, in characters', () => {
  assert.equal(o.organizeProblem({ summary: '😀'.repeat(2000) }), '');
  assert.match(o.organizeProblem({ summary: '😀'.repeat(2001) }), /2,000/);
  assert.equal(o.organizeProblem({ summary: null, language: null }), '');
  assert.match(o.organizeProblem({ language: 'e1' }), /two letters/);
  assert.match(o.organizeProblem({ topics: ['a', 'b', 'c', 'd'] }), /at most 3/);
});

test('the name of a topic', () => {
  assert.equal(o.topicName(' AI / Coding  agents '), 'ai/coding-agents');
  // The test of the server reads the same cases.
  const { good, bad } = JSON.parse(readFileSync(new URL('../../server/src/topic_cases.json', import.meta.url), 'utf8'));
  for (const name of good) assert.equal(o.topicProblem(name, ''), '', name);
  for (const name of bad) assert.match(o.topicProblem(name, ''), /A topic has/, JSON.stringify(name));
  assert.equal(o.topicProblem('ai', 'x'.repeat(200)), '');
  assert.match(o.topicProblem('ai', 'x'.repeat(201)), /200/);
});

test('several topics, one on each line', () => {
  const read = (text) => o.readTopics(text).topics.map((t) => [t.line, t.name, t.description]);
  assert.deepEqual(read('ai — Language  models\r\n\n AI / Agents - Programs - that act \nhome\tFood\ncoding-agents\nold things – From before\nhow-to -'), [
    [1, 'ai', 'Language models'],
    [3, 'ai/agents', 'Programs - that act'],
    [4, 'home', 'Food'],
    [5, 'coding-agents', ''],
    [6, 'old-things', 'From before'],
    [7, 'how-to', ''],
  ]);
  const problem = (text) => o.readTopics(text).problem;
  assert.equal(problem('ai'), '');
  assert.match(problem(' \n'), /one topic on each line/);
  assert.match(problem('ai\n\nfood bread and tea'), /^Line 3: Put a —/);
  assert.match(problem('ai\nhome: Food — x'), /^Line 2: A topic has/);
  assert.match(problem('— only a description'), /^Line 1: /);
  assert.match(problem(' — only a description'), /^Line 1: A topic has/);
  assert.match(problem(`ai — ${'x'.repeat(201)}`), /^Line 1: The description is too long/);
  assert.equal(problem('ai\nfood\nAI — again'), 'Line 3: ai is on line 1 already.');
  const lines = (n) => Array.from({ length: n }, (_, i) => `t${i}`).join('\n');
  assert.equal(o.readTopics(`${lines(100)}\n\n`).topics.length, 100);
  assert.match(problem(lines(101)), /^Line 101: You can add at most 100/);
  assert.deepEqual([o.addedSays(17, 2), o.addedSays(3, 0), o.addedSays(1, 1), o.addedSays(0, 2)], ['Added 17, 2 were there already', 'Added 3', 'Added 1, 1 was there already', 'Nothing new: 2 were there already']);
});

const entry = (before, after, by = 'token') => ({ id: 1, at: '2026-01-01T00:00:00Z', by, token: by === 'token' ? 'laptop' : null, before, after });

test('an entry of the log in words', () => {
  const e = entry({ topics: [], kind: null, problem: 'captcha', title: 'x' }, { topics: ['a', 'b'], kind: 'how-to', problem: null, title: '<b>y</b>' });
  assert.deepEqual(o.entryChanges(e).map((c) => [c.name, c.before, c.after]), [
    ['Title', 'x', '<b>y</b>'],
    ['Kind', '', 'How-to'],
    ['Problem', 'CAPTCHA', ''],
    ['Topics', '', 'a, b'],
  ]);
  assert.deepEqual([o.entryBy(e), o.entryBy({ ...e, token: null }), o.entryBy({ ...e, by: 'user', token: null })], ['laptop', 'A token that is gone', 'You']);
});

test('what an undo did', () => {
  assert.equal(o.undoSays(['title', 'topics'], []), 'Put back: title, topics.');
  assert.match(o.undoSays(['kind'], ['summary']), /^Put back: kind\. Not put back: summary\./);
  assert.match(o.undoSays([], ['summary']), /^Not put back: summary\./);
  assert.equal(o.undoSays([], []), 'There was nothing to put back.');
});

const topic = (name, count, description = '') => ({ name, count, description, made_by: 'machine' });
const all = [topic('ai/agents', 5, 'Programs that act'), topic('travel', 9), topic('ai', 2, 'Models'), topic('food/bread', 1), topic('food/tea', 3)];
const shape = (groups) => groups.map((g) => [g.name, !!g.topic, g.total, g.children.map((t) => t.name)]);

test('topics in groups', () => {
  const totals = new Map([['ai', 6], ['food', 4], ['travel', 9]]);
  assert.deepEqual(shape(o.groupTopics(all, totals, 'name')), [
    ['ai', true, 6, ['ai/agents']],
    ['food', false, 4, ['food/bread', 'food/tea']],
    ['travel', true, 9, []],
  ]);
  assert.deepEqual(shape(o.groupTopics(all, totals, 'count')), [
    ['travel', true, 9, []],
    ['ai', true, 6, ['ai/agents']],
    ['food', false, 4, ['food/tea', 'food/bread']],
  ]);
  // Without the copy nobody knows how many documents a group has, but a topic alone has its own count.
  assert.deepEqual(o.groupTopics(all, null, 'name').map((g) => g.total), [null, null, 9]);
});

test('find a topic by its name or description', () => {
  const find = (q) => shape(o.groupTopics(all, null, 'name', q)).map(([name, , , children]) => [name, ...children]);
  assert.deepEqual(find('that ACT'), [['ai', 'ai/agents']]);
  assert.deepEqual(find('models'), [['ai']]);
  assert.deepEqual(find('food'), [['food', 'food/bread', 'food/tea']]);
  assert.deepEqual(find('nothing'), []);
  assert.deepEqual(o.offeredTopics(all, ['travel'], 'a').map((t) => t.name), ['ai', 'ai/agents', 'food/bread', 'food/tea']);
  assert.deepEqual(o.offeredTopics(all, [], 'act').map((t) => t.name), ['ai/agents']);
});
