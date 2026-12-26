import assert from 'node:assert/strict';
import { test } from 'node:test';
import { linkAfter, linksAfter, shareLink } from '../src/lib/shares.ts';

test('a link starts with the address of the server', () => {
  for (const [server, want] of [
    ['http://127.0.0.1:7878', 'http://127.0.0.1:7878/s/x'],
    ['https://margin.example.com', 'https://margin.example.com/s/x'],
    ['https://example.com/margin', 'https://example.com/margin/s/x'],
    ['https://example.com/margin/', 'https://example.com/margin/s/x'],
    ['https://name:word@example.com/a/b', 'https://example.com/a/b/s/x'],
  ])
    assert.equal(shareLink(server, '/s/x'), want);
});

test('what a toast says of a link', () => {
  for (const change of ['trash', 'restore']) assert.equal(linkAfter(change, false) + linksAfter(change, 0) + linksAfter(change), '');
  assert.equal(linkAfter('restore', true), ' Its public link works again.');
  assert.equal(linkAfter('trash', true), ' Its public link does not work while it is there.');
  // Before the server knows, the link is as it was.
  assert.equal(linkAfter('trash', true, false), ' Its public link works until the server has this change.');
  assert.equal(linkAfter('restore', true, false), ' Its public link works again when the server has this change.');
  assert.equal(linksAfter('restore', 1), ' The public link of 1 document works again.');
  assert.equal(linksAfter('restore', 1200), ' The public links of 1,200 documents work again.');
  assert.equal(linksAfter('trash', 1), ' The public link of 1 document does not work while it is there.');
  assert.equal(linksAfter('trash', 2), ' The public links of 2 documents do not work while they are there.');
});
