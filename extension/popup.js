// The popup: signs in once, then saves the page in the active tab each time it opens.

import * as api from './api.js';

const inExtension = !!globalThis.chrome?.runtime?.id;
const stub = !inExtension && new URLSearchParams(location.search).has('stub');
const { browser } = await import(stub ? './stub.js' : './browser.js');

const $ = (id) => document.getElementById(id);
const PLACES = { inbox: 'Inbox', later: 'Later', shortlist: 'Shortlist', archive: 'Archive', feed: 'Feed' };
const placeButtons = [...$('move').querySelectorAll('button')];

/** The server address and the token. */
let session = {};
/** The document of the page, after it is saved. */
let doc = null;
/** The page as it was sent. */
let page = null;

/** Shows a text in an element, or hides the element when there is none. */
function say(id, text) {
  $(id).textContent = text ?? '';
  $(id).hidden = !text;
}

// ---------------------------------------------------------------- sign in

function showSignIn(notice) {
  $('page').hidden = true;
  $('sign-in').hidden = false;
  say('notice', notice);
  say('sign-in-error');
  $('server').value ||= session.server ?? '';
  warnIfInsecure();
  $($('server').value ? 'email' : 'server').focus();
}

function warnIfInsecure() {
  let insecure = false;
  try {
    insecure = api.isInsecure(api.serverAddress($('server').value));
  } catch {
    // Not a complete address yet.
  }
  $('insecure').hidden = !insecure;
}

async function signIn() {
  const button = $('submit');
  button.disabled = true;
  say('notice');
  say('sign-in-error');
  try {
    const server = api.serverAddress($('server').value);
    const token = await api.signIn(server, $('email').value, $('password').value);
    session = { server, token };
    await browser.store(session);
  } catch (e) {
    say('sign-in-error', e.message);
    return;
  } finally {
    button.disabled = false;
  }
  $('password').value = '';
  await save();
}

async function signOut() {
  const old = session;
  session = { server: old.server };
  await browser.forget();
  const ended = await api.signOut(old).then(
    () => true,
    // A session that the server does not know has ended too.
    (e) => e.status === 401,
  );
  showSignIn(ended ? 'You are signed out.' : 'You are signed out here, but the server did not answer. End the session in Margin, in Settings.');
}

/** True if the error was the end of the session, and the form is shown. */
async function sessionEnded(e) {
  if (e.status !== 401) return false;
  session = { server: session.server };
  await browser.forget();
  showSignIn('Your session has ended. Sign in again.');
  return true;
}

// ---------------------------------------------------------------- the page

function showDoc(state) {
  $('state').textContent = state;
  say('title', doc.title);
  // The app has this address (`address.ts`). A server from before it shows its start page there.
  $('open').href = `${session.server}/read/${encodeURIComponent(doc.id)}`;
  $('move').hidden = false;
  for (const b of placeButtons) b.setAttribute('aria-pressed', String(b.dataset.location === doc.location));
}

async function save() {
  doc = page = null;
  $('sign-in').hidden = true;
  $('page').hidden = false;
  $('open').href = `${session.server}/`;
  $('state').textContent = 'Saving…';
  $('move').hidden = $('again').hidden = true;
  say('title');
  say('error');
  try {
    page = await browser.readPage();
    doc = await api.savePage(session, page);
  } catch (e) {
    if (await sessionEnded(e)) return;
    $('state').textContent = '';
    say('error', e.message);
    // A page that cannot be read or is too large stays that way.
    $('again').hidden = !(page && e.message !== api.TOO_LARGE);
    return;
  }
  showDoc(doc.already_saved ? 'This page is in Margin already' : `Saved to ${PLACES[doc.location]}`);
}

async function move(location) {
  say('error');
  for (const b of placeButtons) b.disabled = true;
  try {
    doc = await api.move(session, doc.id, location).catch(async (e) => {
      if (e.status !== 404) throw e;
      // The document of a page in a web archive can go while Margin reads it: the text is then in the document of the original, which had
      // failed before. Another save finds that one.
      doc = await api.savePage(session, page).catch((again) => {
        // Its words are about the page, and nobody asked for another save.
        throw again.status === 401 ? again : e;
      });
      return api.move(session, doc.id, location);
    });
    showDoc(`Moved to ${PLACES[doc.location]}`);
  } catch (e) {
    if (!(await sessionEnded(e))) say('error', e.message);
  } finally {
    for (const b of placeButtons) b.disabled = false;
  }
}

$('sign-in').addEventListener('submit', (e) => {
  e.preventDefault();
  signIn();
});
$('server').addEventListener('input', warnIfInsecure);
$('sign-out').addEventListener('click', signOut);
$('again').addEventListener('click', save);
for (const b of placeButtons) b.addEventListener('click', () => move(b.dataset.location));

session = await browser.load();
if (session.server && session.token) await save();
else showSignIn();
