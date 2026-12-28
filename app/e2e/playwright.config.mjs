import { defineConfig, devices } from '@playwright/test';

/** The real server with the built app, in Chromium. See `server.mjs` for what each test gets. `pnpm e2e` runs all of it. */
export default defineConfig({
  testDir: '.',
  testMatch: '*.spec.mjs',
  outputDir: '../node_modules/.cache/margin-e2e',
  globalSetup: './build.mjs',
  // One after the other: each test has a server and a browser, and a machine of CI is small.
  workers: 1,
  // A test that works only the second time has found something.
  retries: 0,
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: [['list']],
  use: {
    ...devices['Desktop Chrome'],
    // What a failure looked like. It has only what the tests made.
    trace: 'retain-on-failure',
    // The browser of Playwright without a window is enough, and the smaller download.
    headless: true,
  },
});
