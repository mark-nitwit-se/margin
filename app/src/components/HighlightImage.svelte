<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { addressFor } from '../lib/images';
  import type { Highlight, StoredImage } from '../lib/types';
  import { Image } from '@lucide/svelte';

  /** `images`: the copies of the images of the document, if the screen knows them. */
  let { h, images }: { h: Highlight; images?: StoredImage[] } = $props();

  let el = $state<HTMLElement>();
  let near = $state(false);
  let address = $state<string | null>(null);

  // Loads only what comes into view, because there can be hundreds in a list.
  $effect(() => {
    if (!el) return;
    const watch = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && (near = true), { rootMargin: '300px' });
    watch.observe(el);
    return () => watch.disconnect();
  });

  /** The copy, null if there is none, and undefined if this screen does not know. */
  const hash = $derived(images ? (images.find((i) => i.url === h.image)?.hash ?? null) : h.image_hash);
  const of = $derived(h.doc_id);
  const original = $derived(h.image);

  let load: (fresh: boolean) => void = () => {};
  $effect(() => {
    if (!near || !original) return;
    const [doc, known, from] = [of, hash, original];
    let gone = false;
    let made: string | null = null;
    const free = () => made?.startsWith('blob:') && URL.revokeObjectURL(made);
    let again = false;
    load = async (fresh) => {
      // An image that does not show comes once more from the server.
      if (fresh && (again || !made)) return void (address = null);
      again ||= fresh;
      const found = await api.highlightImage(doc, from, known, fresh).catch(() => null);
      const next = found instanceof Blob ? await Promise.resolve(addressFor(found)).catch(() => null) : found;
      if (gone) return void (next?.startsWith('blob:') && URL.revokeObjectURL(next));
      free();
      made = found instanceof Blob ? next : null;
      address = next;
    };
    untrack(() => load(false));
    return () => {
      gone = true;
      free();
    };
  });
</script>

<span class="thumb" bind:this={el}>
  {#if address}<img src={address} alt="" referrerpolicy="no-referrer" onerror={() => load(true)} />{:else}<Image size={18} />{/if}
</span>

<style>
  .thumb {
    display: grid;
    place-items: center;
    justify-self: start;
    min-width: 72px;
    max-width: 100%;
    height: 96px;
    overflow: hidden;
    border: 1px solid var(--border);
    border-radius: 7px;
    background: var(--well);
    color: var(--faint);
  }
  img {
    display: block;
    max-width: 100%;
    height: 94px;
    object-fit: contain;
  }
</style>
