<script lang="ts">
  import { app } from '../lib/state.svelte';
  import { player } from '../lib/player.svelte';
  import { nextRate, voiceGroups } from '../lib/speech';
  import { AudioLines, LocateFixed, Pause, Play, SkipBack, SkipForward, X } from '@lucide/svelte';

  /** `following`: the view goes with the voice. `onplay` is the key too. */
  let { following, menu = $bindable(), onplay, onback }: { following: boolean; menu: boolean; onplay: () => void; onback: () => void } = $props();

  const playing = $derived(player.state === 'playing');
  const names = new Intl.DisplayNames(undefined, { type: 'language' });
  function nameOf(lang: string): string {
    try {
      return names.of(lang) ?? lang;
    } catch {
      return lang || 'Other';
    }
  }
  const groups = $derived(menu ? voiceGroups(player.voices, player.lang, player.online, navigator.languages, nameOf) : []);
  const online = $derived(player.voices.some((v) => !v.localService));
  const MESSAGES = {
    silent: 'The voice does not speak. Try another one.',
    blocked: 'The browser did not allow the sound. Press play again.',
    network: 'This voice needs a connection. Choose another one, or try again later.',
  };
  const message = $derived(
    player.fault === 'voice'
      ? online
        ? 'The browser has no voice that is on this device.'
        : 'This device has no voice to read with.'
      : player.fault && MESSAGES[player.fault],
  );

  // What is wrong, and what helps, is in the menu.
  $effect(() => {
    if (player.fault) menu = true;
  });

  /** The keys of the reader work again after a click. Who uses the keyboard stays in the field. */
  let byPointer = false;
  const release = (e: Event & { currentTarget: HTMLElement }) => byPointer && e.currentTarget.blur();

  const region = (lang: string) => lang.split(/[-_]/).slice(1).join(' ');
</script>

<div class="listen" role="group" aria-label="Listen">
  {#if menu}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="voices card" onpointerdowncapture={() => (byPointer = true)} onkeydowncapture={() => (byPointer = false)}>
      {#if message}<p class="message" role="alert">{message}</p>{/if}
      {#if groups.length}
        <label>
          <span class="eyebrow">Voice</span>
          <select
            class="input"
            value={String(player.voice ? player.voices.indexOf(player.voice) : '')}
            onchange={(e) => {
              player.setVoice(player.voices[Number(e.currentTarget.value)]);
              release(e);
            }}
          >
            {#each groups as group}
              <optgroup label={group.name}>
                {#each group.voices as v (player.voices.indexOf(v))}
                  <option value={String(player.voices.indexOf(v))}>{v.name}{region(v.lang) && !v.name.includes('(') ? ` (${region(v.lang)})` : ''}{v.localService ? '' : ', online'}</option>
                {/each}
              </optgroup>
            {/each}
          </select>
        </label>
      {/if}
      <label class="toggle">
        <input
          type="checkbox"
          checked={app.settings.onlineVoices}
          onchange={(e) => {
            app.setOnlineVoices(e.currentTarget.checked);
            // Offline, nothing changed.
            e.currentTarget.checked = app.settings.onlineVoices;
            release(e);
          }}
        />
        Also voices that send the text to the maker of the browser
      </label>
      <p class="about">The browser says that the other voices are on this device. They also work without a connection.</p>
    </div>
  {/if}

  <div class="side">
    {#if !following}
      <button class="btn back" title="Back to the spoken sentence" aria-label="Back to the spoken sentence" onclick={onback}><LocateFixed size={15} /> <span>Back to the spoken sentence</span></button>
    {/if}
  </div>
  <button class="icon-btn" title="Previous sentence" aria-label="Previous sentence" disabled={player.index === 0} onclick={() => player.step(-1)}><SkipBack size={16} /></button>
  <button class="icon-btn play" title={app.withKey(playing ? 'Pause' : 'Play', 'reading.listen')} aria-label={playing ? 'Pause' : 'Play'} onclick={onplay}>
    {#if playing}<Pause size={18} />{:else}<Play size={18} />{/if}
  </button>
  <button class="icon-btn" title="Next sentence" aria-label="Next sentence" disabled={player.index >= player.count - 1} onclick={() => player.step(1)}><SkipForward size={16} /></button>
  <div class="side end">
    <button class="icon-btn rate" title="Speed" aria-label="Speed {player.rate}" onclick={() => app.setSpeechRate(nextRate(player.rate))}>{player.rate}×</button>
    <button class={['icon-btn', menu && 'active']} title="Voice" aria-label="Voice" aria-expanded={menu} onclick={() => (menu = !menu)}><AudioLines size={16} /></button>
    <button class="icon-btn" title="Stop listening" aria-label="Stop listening" onclick={() => player.stop()}><X size={17} /></button>
  </div>
</div>

<style>
  .listen {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    height: 48px;
    flex: none;
    padding: 0 10px;
    border-top: 1px solid var(--border);
  }
  .side {
    flex: 1 1 0;
    display: flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
  }
  .end {
    justify-content: flex-end;
  }
  .icon-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .play {
    width: 38px;
    height: 38px;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .rate {
    width: auto;
    min-width: 44px;
    font-size: 12.5px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  .back {
    min-width: 0;
    height: 32px;
    white-space: nowrap;
    color: var(--accent);
  }
  .back span {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .voices {
    position: absolute;
    right: 8px;
    bottom: calc(100% + 6px);
    z-index: 20;
    width: min(300px, calc(100% - 16px));
    display: grid;
    gap: 10px;
    padding: 12px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-menu);
  }
  .voices label:not(.toggle) {
    display: grid;
    gap: 6px;
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .toggle input {
    flex: none;
    accent-color: var(--accent);
  }
  p {
    margin: 0;
  }
  .about {
    color: var(--muted);
    font-size: 12.5px;
    line-height: 1.45;
  }
  .message {
    font-weight: 600;
  }
  option,
  optgroup {
    background: var(--panel-solid);
    color: var(--text);
  }
  @media (max-width: 760px), (pointer: coarse) {
    .listen {
      height: 52px;
      gap: 2px;
      padding: 0 6px;
    }
    .play {
      width: 42px;
      height: 42px;
    }
  }
  /* Only the sign has room. */
  @media (max-width: 760px) {
    .side {
      flex: 0 0 auto;
      min-width: 40px;
    }
    .listen {
      justify-content: space-between;
    }
    .back {
      width: 40px;
      padding: 0;
      justify-content: center;
    }
    .back span {
      display: none;
    }
  }
</style>
