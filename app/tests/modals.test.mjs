import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Modals } from '../src/lib/modals.ts';

/** Dialogs and a page, where the focus is a name. */
function setup() {
  let focus = 'page';
  let open = [];
  const closed = [];
  const options = [];
  const place = (name) => ({ focus: (how) => (options.push(how), (focus = name)) });
  const modals = new Modals({ show: (now) => (open = now), isFree: () => focus === '' });
  const make = (name, alsoOut) => {
    const modal = {
      name,
      escape: () => modal.close(),
      // As in the app: a dialog that is gone already has nothing left to take out.
      close() {
        closed.push(name);
        modals.leave(modal);
        if (alsoOut) modals.leave(alsoOut);
      },
      focus: () => (focus = name),
    };
    return modal;
  };
  return {
    modals, place, make, closed, options,
    open: () => open.map((m) => m.name),
    focus: () => focus,
    /** The focus goes away with a dialog that had it. */
    set: (name) => (focus = name),
    later: () => new Promise((r) => setTimeout(r, 5)),
  };
}

test('the last dialog is on top, and the focus goes back step by step', async () => {
  const { modals, place, make, open, focus, set, later } = setup();
  const [metadata, problems] = [make('metadata'), make('problems')];
  modals.enter(metadata, place('field'));
  modals.enter(problems, place('toast'));
  assert.deepEqual(open(), ['metadata', 'problems']);
  assert.equal(modals.top, problems);
  modals.leave(problems);
  set('');
  assert.equal(modals.top, metadata);
  await later();
  // Not to what opened the second one.
  assert.equal(focus(), 'metadata');
  modals.leave(metadata);
  set('');
  await later();
  assert.equal(focus(), 'field');
  assert.deepEqual(open(), []);
});

test('a dialog that takes the place of another gives the focus back to where that one had it from', async () => {
  for (const order of ['leave first', 'enter first']) {
    const { modals, place, make, focus, set, later } = setup();
    const [palette, add] = [make('palette'), make('add')];
    modals.enter(palette, place('search'));
    set('');
    if (order === 'leave first') modals.leave(palette);
    modals.enter(add, null);
    if (order !== 'leave first') modals.leave(palette);
    set('add');
    await later();
    assert.equal(focus(), 'add', order);
    modals.leave(add);
    set('');
    await later();
    assert.equal(focus(), 'search', order);
  }
});

test('the focus stays where something else put it', async () => {
  const { modals, place, make, focus, set, later } = setup();
  const palette = make('palette');
  modals.enter(palette, place('list'));
  modals.leave(palette);
  set('find');
  await later();
  assert.equal(focus(), 'find');
  // And the place from before is forgotten.
  modals.enter(palette, null);
  modals.leave(palette);
  set('');
  await later();
  assert.equal(focus(), '');
});

test('a lower dialog that goes away changes nothing for the top one', async () => {
  const { modals, place, make, open, focus, set, later } = setup();
  const [bulk, problems] = [make('bulk'), make('problems')];
  modals.enter(bulk, place('list'));
  modals.enter(problems, null);
  set('problems');
  modals.leave(bulk);
  await later();
  assert.deepEqual(open(), ['problems']);
  assert.equal(focus(), 'problems');
  modals.leave(problems);
  set('');
  await later();
  assert.equal(focus(), 'list');
});

test('all close, the top one first, also if closing one takes others out', async () => {
  const { modals, place, make, open, closed, focus, set, later } = setup();
  const a = make('a');
  const b = make('b');
  const c = make('c', b);
  modals.enter(a, place('list'));
  modals.enter(b, null);
  modals.enter(c, null);
  modals.closeAll();
  // The second one hears of it too, although it is out already.
  assert.deepEqual(closed, ['c', 'b', 'a']);
  assert.deepEqual(open(), []);
  assert.equal(modals.top, undefined);
  set('');
  await later();
  assert.equal(focus(), 'list');
});

test('two that leave at once give the focus back once, to the page', async () => {
  for (const order of [[0, 1], [1, 0]]) {
    const { modals, place, make, open, focus, set, later, options } = setup();
    const both = [make('metadata'), make('problems')];
    modals.enter(both[0], place('field'));
    modals.enter(both[1], null);
    for (const i of order) modals.leave(both[i]);
    set('');
    await later();
    assert.deepEqual(open(), []);
    assert.equal(focus(), 'field');
    // And the page does not scroll to it.
    assert.deepEqual(options, [{ preventScroll: true }]);
  }
});

test('one that is not in the stack changes nothing when it leaves', async () => {
  const { modals, place, make, open, focus, set, later } = setup();
  const [add, stranger] = [make('add'), make('stranger')];
  modals.leave(stranger);
  modals.enter(add, place('field'));
  modals.leave(stranger);
  set('');
  await later();
  assert.deepEqual(open(), ['add']);
  // Nothing took the focus, so nothing gives it.
  assert.equal(focus(), '');
  modals.leave(add);
  modals.leave(add);
  await later();
  assert.equal(focus(), 'field');
});

test('a dialog that opens after the focus was given back has a place of its own', async () => {
  const { modals, place, make, focus, set, later } = setup();
  const [palette, add] = [make('palette'), make('add')];
  modals.enter(palette, place('search'));
  modals.leave(palette);
  set('');
  await later();
  assert.equal(focus(), 'search');
  modals.enter(add, place('button'));
  modals.leave(add);
  set('');
  await later();
  assert.equal(focus(), 'button');
});
