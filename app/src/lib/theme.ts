import type { Theme } from './types';

/** The choice on this device. The screens before the sign-in use it, and the script in `index.html` sets it before the first paint. */
const KEY = 'margin.theme';

export const THEMES: Record<Theme, string> = { dark: 'Dark', light: 'Light', sepia: 'Sepia', auto: 'Automatic' };

/** The theme in the settings as the server gave them, or on this device. It can be missing or damaged. */
export function readTheme(value: unknown): Theme {
  return typeof value === 'string' && Object.hasOwn(THEMES, value) ? (value as Theme) : 'dark';
}

function saved(): Theme {
  try {
    return readTheme(localStorage.getItem(KEY));
  } catch {
    return 'dark';
  }
}

const systemIsLight = matchMedia('(prefers-color-scheme: light)');
let current = saved();

function show() {
  const root = document.documentElement;
  root.dataset.theme = current === 'auto' ? (systemIsLight.matches ? 'light' : 'dark') : current;
  // The bar of the browser on a phone has the colour of the page.
  document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')!.content = getComputedStyle(root).getPropertyValue('--bg').trim();
}

systemIsLight.addEventListener('change', show);

/** Shows a theme at once, and keeps it for the next start on this device. */
export function applyTheme(theme: Theme) {
  current = theme;
  try {
    localStorage.setItem(KEY, theme);
  } catch {
    // Without storage the theme comes with the settings, after the sign-in.
  }
  show();
}
