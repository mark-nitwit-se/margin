import { app } from './state.svelte';
import type { View } from './types';

type Section = NonNullable<Extract<View, { kind: 'settings' }>['section']>;

/** Attached to a section of Settings: it scrolls into view when something opens Settings at it, such as the command palette. */
export const settingsSection = (name: Section, block: 'start' | 'center' = 'start') => (section: Element) => {
  if (app.view.kind === 'settings' && app.view.section === name) section.scrollIntoView({ block });
};
