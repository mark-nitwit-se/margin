/** `test` with the server of the test (`margin`), the site with pages to save (`site`) and a page that may have no error. */
import { test as base, expect } from '@playwright/test';
import { Margin, OWNER } from './server.mjs';
import { startSite } from './site.mjs';

export { expect };

export const test = base.extend({
  /** A server without an account. */
  empty: async ({}, use, info) => {
    const margin = await Margin.start();
    try {
      await use(margin);
    } finally {
      if (info.status !== info.expectedStatus) await info.attach('server.log', { body: margin.log });
      await margin.remove();
    }
  },

  /** A server with the first account, and a session for `margin.api`. */
  margin: async ({ empty }, use) => {
    await empty.setup();
    await use(empty);
  },

  site: async ({}, use) => {
    const site = await startSite();
    try {
      await use(site);
    } finally {
      await site.close();
    }
  },

  /** The errors that the console may have in this test. */
  allowed: [/^$/, { option: true }],

  /** It needs the server, so that the server is there until the page is checked: the last requests of a test may come late. */
  page: async ({ page, allowed, empty: _ }, use) => {
    const problems = [];
    page.on('pageerror', (e) => problems.push(`uncaught: ${e.stack ?? e}`));
    page.on('console', (m) => {
      const text = `${m.text()} (${m.location().url})`;
      if (m.type() === 'error' && !allowed.test(text)) problems.push(text);
    });
    await use(page);
    expect(problems, 'errors in the browser').toEqual([]);
  },

  /** The app with the owner signed in, at Home. */
  app: async ({ page, margin }, use) => {
    await page.goto(margin.url);
    await signIn(page);
    await use(page);
  },
});

/** In a new account the label has a hint too. */
export const password = (page) => page.getByRole('textbox', { name: /^Password/ });

export async function signIn(page) {
  await page.getByLabel('Email address').fill(OWNER.email);
  await password(page).fill(OWNER.password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(sidebar(page, 'Home')).toBeVisible();
}

/** An entry of the sidebar. Its name can have a count behind it. */
export const sidebar = (page, name) => page.getByRole('complementary').getByRole('button', { name: new RegExp(`^${name}( \\d+)?$`) });

/** The row of a document in a list. */
export const row = (page, title) => page.getByRole('main').locator('.row').filter({ has: page.getByText(title, { exact: true }) });
