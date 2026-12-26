<script lang="ts">
  import type { Doc } from '../lib/types';
  import { hueOf } from '../lib/util';
  import { FileText, Rss } from '@lucide/svelte';

  let { doc, size = 'row' }: { doc: Doc; size?: 'row' | 'card' | 'hero' } = $props();
  /** The address that did not load. The document can get another one. */
  let failed = $state('');
  const hue = $derived(hueOf(doc.site_name || doc.title));
  const letter = $derived((doc.site_name || doc.title || '?').trim().charAt(0).toUpperCase());
</script>

<div class="cover {size}" style="--h:{hue}">
  {#if doc.image_url && doc.image_url !== failed}
    <img src={doc.image_url} alt="" loading="lazy" referrerpolicy="no-referrer" onerror={() => (failed = doc.image_url ?? '')} />
  {:else if doc.category === 'pdf'}
    <FileText size={size === 'row' ? 20 : 30} />
    <span class="badge">PDF</span>
  {:else if doc.category === 'rss' && size === 'row'}
    <Rss size={18} />
  {:else}
    <span class="letter">{letter}</span>
  {/if}
</div>

<style>
  .cover {
    position: relative;
    flex: none;
    display: grid;
    place-items: center;
    overflow: hidden;
    border-radius: 8px;
    color: hsla(var(--h), var(--cover-ink));
    background:
      radial-gradient(120% 90% at 20% 10%, hsla(var(--h), var(--cover-glow)), transparent 60%),
      linear-gradient(150deg, hsl(var(--h), var(--cover-from)), hsl(calc(var(--h) + 50), var(--cover-to)));
    border: 1px solid var(--cover-line);
  }
  .row {
    width: 76px;
    height: 54px;
  }
  .card {
    width: 100%;
    aspect-ratio: 16 / 10;
    border-radius: 10px;
    /* The name is also the one of a glass card in app.css. */
    box-shadow: none;
  }
  .hero {
    width: 132px;
    height: 132px;
    border-radius: 10px;
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .letter {
    font-family: var(--serif);
    font-size: 24px;
    font-weight: 600;
  }
  .card .letter,
  .hero .letter {
    font-size: 48px;
  }
  .badge {
    position: absolute;
    bottom: 4px;
    right: 5px;
    font-size: 8.5px;
    font-weight: 800;
    letter-spacing: 0.06em;
    opacity: 0.8;
  }
</style>
