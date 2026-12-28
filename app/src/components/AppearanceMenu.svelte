<script lang="ts">
  import type { Snippet } from 'svelte';
  import { shortBar } from '../lib/layout.svelte';
  import { LAYOUTS } from '../lib/pages';
  import { app } from '../lib/state.svelte';
  import type { Layout } from '../lib/types';
  import ThemeChoice from './ThemeChoice.svelte';
  import { ALargeSmall, Ellipsis, Minus, Plus } from '@lucide/svelte';

  /** The button of the reader for how the text looks, with its menu. In a short bar it is the menu for all that has no room there. */
  let {
    open,
    pages,
    ontoggle,
    onlayout,
    children,
  }: {
    open: boolean;
    /** The document can have pages, so there is a layout to choose. */
    pages: boolean;
    ontoggle: () => void;
    onlayout: (layout: Layout) => void;
    /** What comes before the appearance. */
    children?: Snippet;
  } = $props();

  const s = $derived(app.settings);

  function step(key: 'fontSize' | 'lineHeight' | 'width', delta: number, min: number, max: number) {
    app.updateSettings({ [key]: Math.round(Math.max(min, Math.min(max, s[key] + delta)) * 100) / 100 });
  }
</script>

<div class="menu-wrap">
  <button class={['icon-btn', open && 'active']} title={shortBar.current ? 'More' : 'Appearance'} aria-expanded={open} onclick={ontoggle}>
    {#if shortBar.current}<Ellipsis size={18} />{:else}<ALargeSmall size={17} />{/if}
  </button>
  {#if open}
    <div class="menu-card card">
      {@render children?.()}
      <ThemeChoice />
      {#if pages}
        <div class="seg" role="group" aria-label="Layout">
          {#each Object.entries(LAYOUTS) as [layout, label] (layout)}
            <button class={{ on: s.layout === layout }} aria-pressed={s.layout === layout} title={app.withKey('Layout', 'reading.layout')} onclick={() => onlayout(layout as Layout)}>{label}</button>
          {/each}
        </div>
      {/if}
      <div class="seg">
        {#each ['serif', 'sans', 'mono'] as const as f (f)}
          <button class={{ on: s.font === f }} onclick={() => app.updateSettings({ font: f })}>{f === 'serif' ? 'Serif' : f === 'sans' ? 'Sans' : 'Mono'}</button>
        {/each}
      </div>
      {#snippet stepper(label: string, value: string, key: 'fontSize' | 'lineHeight' | 'width', d: number, min: number, max: number)}
        <div class="stepper">
          <span>{label}</span>
          <button class="icon-btn" title="Decrease" aria-label="Decrease {label.toLowerCase()}" onclick={() => step(key, -d, min, max)}><Minus size={13} /></button>
          <b>{value}</b>
          <button class="icon-btn" title="Increase" aria-label="Increase {label.toLowerCase()}" onclick={() => step(key, d, min, max)}><Plus size={13} /></button>
        </div>
      {/snippet}
      {@render stepper('Font size', `${s.fontSize}`, 'fontSize', 1, 13, 30)}
      {@render stepper('Line spacing', s.lineHeight.toFixed(1), 'lineHeight', 0.1, 1.2, 2.4)}
      {@render stepper('Line width', `${s.width}`, 'width', 40, 480, 1000)}
      <label class="toggle">
        <input type="checkbox" checked={s.autoHighlight} onchange={(e) => {
          app.updateSettings({ autoHighlight: e.currentTarget.checked });
          // Offline, nothing changed.
          e.currentTarget.checked = s.autoHighlight;
        }} />
        Highlight on selection
      </label>
    </div>
  {/if}
</div>

<!-- The styles of the menu and its rows are in `app.css`, because the bar of the reader has the same. -->
<style>
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
  }
  .toggle input {
    accent-color: var(--accent);
  }
</style>
