<script lang="ts">
  import { Eye, EyeOff } from '@lucide/svelte';

  let {
    value = $bindable(),
    label,
    fresh = false,
    input = $bindable(),
  }: { value: string; label: string; /** A new password, not one that exists. */ fresh?: boolean; input?: HTMLInputElement } = $props();

  let shown = $state(false);
</script>

<label>
  <span class="eyebrow">{label}</span>
  <span class="box">
    <input
      bind:this={input}
      class="input"
      type={shown ? 'text' : 'password'}
      autocomplete={fresh ? 'new-password' : 'current-password'}
      minlength={fresh ? 10 : undefined}
      required
      spellcheck="false"
      autocapitalize="off"
      bind:value
    />
    <button type="button" title={shown ? 'Hide the password' : 'Show the password'} aria-label={shown ? 'Hide the password' : 'Show the password'} onclick={() => (shown = !shown)}>
      {#if shown}<EyeOff size={15} />{:else}<Eye size={15} />{/if}
    </button>
  </span>
  {#if fresh}<span class="hint">10 characters or more</span>{/if}
</label>

<style>
  label {
    display: grid;
    gap: 6px;
  }
  .box {
    position: relative;
  }
  .input {
    padding-right: 38px;
  }
  button {
    position: absolute;
    top: 0;
    right: 0;
    width: 36px;
    height: 34px;
    display: grid;
    place-items: center;
    color: var(--faint);
  }
  button:hover {
    color: var(--accent);
  }
  .hint {
    font-size: 12px;
    color: var(--faint);
  }
  @media (max-width: 760px), (pointer: coarse) {
    .input {
      padding-right: 44px;
    }
  }
</style>
