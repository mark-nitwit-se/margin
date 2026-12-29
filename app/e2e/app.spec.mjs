// The main ways through the app, with nothing between the browser and the database that is not real.
import { OWNER, SETUP_TOKEN, until } from './server.mjs';
import { smallPdf } from './site.mjs';
import { expect, password, row, sidebar, signIn, test } from './test.mjs';

const HARBOUR = 'The quiet harbour';
const LIGHTHOUSE = 'The old lighthouse';

test('the first account, out and in again', async ({ page, empty }) => {
  await page.goto(empty.url);
  await expect(page.getByRole('heading', { name: 'Set up this server' })).toBeVisible();
  await page.getByLabel('Setup token').fill(SETUP_TOKEN);
  await page.getByLabel('Your name').fill(OWNER.name);
  await page.getByLabel('Email address').fill(OWNER.email);
  await password(page).fill(OWNER.password);
  await page.getByRole('button', { name: 'Create the account' }).click();
  await expect(sidebar(page, 'Home')).toBeVisible();

  await page.getByRole('button', { name: 'Your account' }).click();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Sign in' })).toBeVisible();
  // Nobody is signed in after a reload either.
  await page.reload();
  await expect(page.getByRole('heading', { name: 'Sign in' })).toBeVisible();
  await signIn(page);
  await page.reload();
  await expect(sidebar(page, 'Home')).toBeVisible();
});

/** Where some words begin and end on the screen. They can be on two lines, as the fonts of a machine decide. `nth` counts from 0. */
const placeOf = (article, words, nth) =>
  article.evaluate(
    (root, [words, nth]) => {
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let node; (node = walker.nextNode()); ) {
        const at = node.data.indexOf(words);
        if (at < 0 || nth-- > 0) continue;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + words.length);
        const rects = [...range.getClientRects()];
        const [first, last] = [rects[0], rects[rects.length - 1]];
        return { left: first.left, y: first.top + first.height / 2, right: last.right, endY: last.top + last.height / 2 };
      }
    },
    [words, nth],
  );

test('a saved page, a highlight and its note', async ({ app: page, margin, site }) => {
  await page.keyboard.press('a');
  const dialog = page.getByRole('dialog', { name: 'Save a link' });
  await dialog.getByPlaceholder('https://…').fill(`${site.url}/harbour`);
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog).toBeHidden();
  await sidebar(page, 'Inbox').click();
  // Its title comes with the text, when the server has read the page.
  await row(page, HARBOUR).click();
  await expect(page.getByRole('heading', { name: HARBOUR, level: 1 })).toBeVisible();

  // The same words are in each paragraph. These are those of the third one.
  const [words, nth] = ['quiet harbour', 2];
  const article = page.locator('.article');
  await expect(article).toContainText('Paragraph 40');
  const { left, right, y, endY } = await placeOf(article, words, nth);
  await page.mouse.move(left + 1, y);
  await page.mouse.down();
  await page.mouse.move(right - 1, endY, { steps: 5 });
  await page.mouse.up();

  const marks = article.locator('mark');
  const isMarked = async () => {
    await expect(marks).toHaveText([words]);
    await expect(article.locator('p', { has: page.locator('mark') })).toHaveText(/^Paragraph 3 /);
  };
  await isMarked();
  await until('the server has the highlight', async () => (await margin.api('GET', '/highlights')).length === 1);
  await page.reload();
  await isMarked();

  await marks.click();
  const note = page.getByPlaceholder('Add a note…');
  await note.fill('Where the boats wait');
  await note.press('ControlOrMeta+Enter');
  await until('the server has the note', async () => (await margin.api('GET', '/highlights'))[0].note === 'Where the boats wait');
  await page.reload();
  await isMarked();
  await marks.click();
  await expect(note).toHaveValue('Where the boats wait');
});

test('a new version of a page takes the highlight along', async ({ app: page, margin, site }) => {
  const { id } = await margin.save(`${site.url}/longer`);
  await sidebar(page, 'Inbox').click();
  await row(page, 'The story').click();
  const article = page.locator('.scroll .article');
  await expect(article).toContainText('Paragraph 40');
  const { left, right, y, endY } = await placeOf(article, 'quiet harbour', 1);
  await page.mouse.move(left + 1, y);
  await page.mouse.down();
  await page.mouse.move(right - 1, endY, { steps: 5 });
  await page.mouse.up();
  const marked = article.locator('p', { has: page.locator('mark') });
  await expect(marked).toHaveText(/^Paragraph 2 /);

  await page.getByRole('button', { name: 'Fetch again', exact: true }).click();
  await expect(page.getByText(/^New version: [\d,]+ words/)).toBeVisible();
  // It is only to look at. The document is still the old one.
  await page.getByRole('button', { name: 'Show new' }).click();
  await expect(page.getByRole('heading', { name: 'The longer story', level: 1 })).toBeVisible();
  expect((await margin.api('GET', `/documents/${id}`)).title).toBe('The story');
  await page.getByRole('button', { name: 'Keep new' }).click();
  await expect(page.getByRole('button', { name: 'Keep new' })).toBeHidden();
  await expect(article).toContainText('This was not there before');
  await expect(marked).toHaveText(/^Paragraph 2 /);
  await page.reload();
  await expect(article).toContainText('This was not there before');
  await expect(marked).toHaveText(/^Paragraph 2 /);
});

test('lists, undo, and the address', async ({ app: page, margin, site }) => {
  const harbour = await margin.save(`${site.url}/harbour`);
  await margin.save(`${site.url}/lighthouse`);
  await sidebar(page, 'Inbox').click();
  await expect(page).toHaveURL(`${margin.url}/inbox`);
  await expect(row(page, HARBOUR)).toBeVisible();

  // The newest one is first, and has the focus.
  const inArchive = (n) => until(`the server has ${n} in the archive`, async () => (await margin.api('GET', '/documents?location=archive')).length === n);
  await page.keyboard.press('e');
  await expect(row(page, LIGHTHOUSE)).toBeHidden();
  await inArchive(1);
  await page.keyboard.press('z');
  await expect(row(page, LIGHTHOUSE)).toBeVisible();
  await inArchive(0);
  await page.keyboard.press('e');
  await expect(row(page, LIGHTHOUSE)).toBeHidden();
  await inArchive(1);
  await page.reload();
  await expect(row(page, HARBOUR)).toBeVisible();
  await expect(row(page, LIGHTHOUSE)).toBeHidden();
  await sidebar(page, 'Archive').click();
  await expect(row(page, LIGHTHOUSE)).toBeVisible();
  await expect(row(page, HARBOUR)).toBeHidden();

  // To Later, and the address goes along.
  await sidebar(page, 'Inbox').click();
  await expect(row(page, HARBOUR)).toBeVisible();
  await page.keyboard.press('l');
  await expect(row(page, HARBOUR)).toBeHidden();
  await sidebar(page, 'Later').click();
  await expect(page).toHaveURL(`${margin.url}/later`);
  await row(page, HARBOUR).click();
  await expect(page).toHaveURL(`${margin.url}/read/${harbour.id}`);

  // The place in the text stays too.
  const twentieth = page.getByText(/^Paragraph 20 /);
  await expect(twentieth).not.toBeInViewport();
  await page.getByText(/^Paragraph 1 /).hover();
  await until('paragraph 20 shows', async () => {
    await page.mouse.wheel(0, 300);
    return twentieth.evaluate((p) => p.getBoundingClientRect().bottom < innerHeight);
  });
  // The line on top of the reader is where the user is. The server hears of it when the scrolling has ended.
  const shown = () => page.locator('.reader .progress i').evaluate((line) => parseFloat(line.style.width) / 100);
  await until('the server has the place', async () => Math.abs((await margin.api('GET', `/documents/${harbour.id}`)).reading_progress - (await shown())) < 0.001);
  await page.reload();
  await expect(page).toHaveURL(`${margin.url}/read/${harbour.id}`);
  await expect(twentieth).toBeInViewport();
  await page.goBack();
  await expect(page).toHaveURL(`${margin.url}/later`);
  await expect(row(page, HARBOUR)).toBeVisible();
});

test.describe('without a server', () => {
  test.use({ allowed: /net::ERR_(CONNECTION_REFUSED|INCOMPLETE_CHUNKED_ENCODING)/ });

  test('the app starts from this device, and a change arrives once', async ({ app: page, margin, site }) => {
    const { id } = await margin.save(`${site.url}/harbour`);
    await margin.save(`${site.url}/lighthouse`);
    await sidebar(page, 'Inbox').click();
    await expect(row(page, HARBOUR)).toBeVisible();
    await page.evaluate(() => navigator.serviceWorker.ready.then(() => {}));
    await until('the copy has both documents', () => page.evaluate(storedDocuments).then((ids) => ids.length === 2));

    await margin.down();
    await page.reload();
    await expect(page.getByRole('status')).toContainText('Offline');
    await expect(row(page, LIGHTHOUSE)).toBeVisible();
    const moves = [];
    page.on('response', (r) => r.request().method() === 'PATCH' && r.url().endsWith(`/documents/${id}`) && moves.push([r.status(), r.request().postDataJSON()]));
    await row(page, HARBOUR).hover();
    await page.keyboard.press('e');
    await expect(row(page, HARBOUR)).toBeHidden();
    await expect(page.getByRole('status')).toContainText('1 change waits');
    // It is safe on the device, not only in this page.
    await page.reload();
    await expect(page.getByRole('status')).toContainText('1 change waits');
    await expect(row(page, HARBOUR)).toBeHidden();
    expect(await page.evaluate(waitingChanges)).toBe(1);

    await margin.up();
    await expect(page.getByRole('status')).toBeHidden({ timeout: 45_000 });
    expect(await margin.sql('SELECT location FROM documents WHERE id = $1', [id])).toEqual([{ location: 'archive' }]);
    // One request. The queue is empty, so nothing comes later.
    await until('the queue is empty', () => page.evaluate(waitingChanges).then((n) => n === 0));
    expect(moves).toEqual([[200, { location: 'archive' }]]);
    await sidebar(page, 'Archive').click();
    await expect(row(page, HARBOUR)).toBeVisible();
  });
});

/** Reads a store of the copy on the device. This runs in the page. */
const openCopy = `async (read) => {
  const { name } = (await indexedDB.databases()).find((d) => d.name.startsWith('margin:') && !d.name.endsWith(':files')) ?? {};
  if (!name) return null;
  const db = await new Promise((go, fail) => { const o = indexedDB.open(name); o.onsuccess = () => go(o.result); o.onerror = () => fail(o.error); });
  try { return await new Promise((go, fail) => { const r = read(db); r.onsuccess = () => go(r.result); r.onerror = () => fail(r.error); }); } finally { db.close(); }
}`;
const storedDocuments = `(${openCopy})((db) => db.transaction('documents').objectStore('documents').getAllKeys()).then((ids) => ids ?? [])`;
const waitingChanges = `(${openCopy})((db) => db.transaction('meta').objectStore('meta').get('queue')).then((queue) => (queue ?? []).length)`;

test('a PDF', async ({ app: page }) => {
  const choosing = page.waitForEvent('filechooser');
  await page.keyboard.press('u');
  const title = 'Tides of the harbour';
  const lines = ['The water comes in twice a day, and it goes out twice a day.', 'Each tide is a little later than the one before.'];
  await (await choosing).setFiles({ name: 'tides.pdf', mimeType: 'application/pdf', buffer: smallPdf(title, lines) });
  await sidebar(page, 'Inbox').click();
  await row(page, title).click();

  // The page has its text on top, and something is drawn on it.
  await expect(page.locator('.textLayer')).toContainText('twice a day');
  await expect
    .poll(() => page.locator('.pdf-canvas').evaluate((c) => new Set(c.getContext('2d').getImageData(0, 0, c.width, c.height).data).size))
    .toBeGreaterThan(5);
  await page.getByRole('group', { name: 'View of the PDF' }).getByRole('button', { name: 'Text' }).click();
  await expect(page.locator('.article')).toContainText('Each tide is a little later');
});

test('dialogs and the palette', async ({ app: page, margin }) => {
  const add = page.getByRole('dialog', { name: 'Save a link' });
  await page.keyboard.press('a');
  await expect(add.getByPlaceholder('https://…')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(add).toBeHidden();

  const palette = page.getByRole('dialog', { name: 'Command palette' });
  await page.keyboard.press('ControlOrMeta+k');
  await expect(palette).toBeVisible();
  await page.keyboard.type('go to trash');
  await expect(palette.getByRole('button').first()).toHaveText(/Go to Trash/);
  await page.keyboard.press('Enter');
  await expect(palette).toBeHidden();
  await expect(page.getByRole('heading', { name: 'Trash' })).toBeVisible();
  await expect(page).toHaveURL(`${margin.url}/trash`);
});
