<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { Copy } from '@lucide/svelte';
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { ApiToken, TokenScope } from '../lib/types';
  import { copyText, focusAfterKey, relativeDate } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let tokens = $state<ApiToken[]>([]);
  let naming = $state(false);
  let name = $state('');
  let scope = $state<TokenScope>('add');
  let error = $state('');
  let busy = $state(false);
  /** The new token, only here and only until "Done" or until the user leaves Settings. Never put it in `app`. */
  let made = $state<{ id: string; name: string; token: string } | null>(null);
  /** An older server does not know the scopes and makes a token that only adds links. */
  let onlyAdds = $state(false);
  let revoking = $state<ApiToken | null>(null);
  let section: HTMLElement;
  let nameField = $state<HTMLInputElement>();
  let tokenField = $state<HTMLInputElement>();
  let newButton = $state<HTMLButtonElement>();

  onMount(load);

  // The command palette opens Settings at this section.
  $effect(() => {
    if (app.view.kind === 'settings' && app.view.section === 'tokens') section.scrollIntoView({ block: 'start' });
  });

  async function load() {
    try {
      tokens = await api.tokens();
    } catch (e) {
      app.error(e);
    }
  }

  async function startNaming() {
    naming = true;
    name = error = '';
    scope = 'add';
    await tick();
    nameField?.focus();
  }

  /** Closes the form or the new token. After this, the token is nowhere in the app. */
  function close(e: MouseEvent) {
    naming = false;
    made = null;
    focusAfterKey(e, () => newButton);
  }

  async function create(e: Event) {
    e.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    try {
      const { id, name: saved, token, scope: given } = await api.createToken(name, scope);
      made = { id, name: saved, token };
      onlyAdds = (given ?? 'add') !== scope;
      naming = false;
      await load();
      await tick();
      tokenField?.focus();
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  async function copy(e: MouseEvent) {
    const button = e.currentTarget as HTMLElement;
    const done = made && (await copyText(made.token));
    // After the copy, which can take the focus for a moment.
    focusAfterKey(e, () => button);
    if (done) app.toast('Token copied');
    else app.toast('Select the token and copy it by hand', 'error');
  }

  async function revoke() {
    const { id } = revoking!;
    await api.revokeToken(id);
    if (made?.id === id) made = null;
    app.toast('Token revoked');
    await load();
  }

  const SCOPES: { id: TokenScope; name: string; text: string }[] = [
    { id: 'add', name: 'Add only', text: 'Can save links and pages, and nothing else.' },
    { id: 'read', name: 'Read and add', text: 'Can also read the library.' },
    { id: 'organize', name: 'Organize', text: 'Can read the library, and write summaries, kinds, topics and better titles. Cannot add links.' },
  ];
  const scopeName = (t: ApiToken) => SCOPES.find((s) => s.id === (t.scope ?? 'add'))?.name;

  const used = (t: ApiToken) => {
    if (!t.last_used_at) return 'Never';
    const when = relativeDate(t.last_used_at);
    return when === 'now' ? 'a moment ago' : /^\d+[mhd]$/.test(when) ? `${when} ago` : when;
  };
</script>

<section bind:this={section}>
  <div class="eyebrow">API tokens</div>
  <p>A key for a phone Shortcut or a script. No token can delete anything, or change your tags, notes and highlights.</p>
  {#if made}
    <div class="made">
      <label>
        <span>The token “{made.name}”</span>
        <input class="input" bind:this={tokenField} readonly value={made.token} autocomplete="off" spellcheck="false" onfocus={(e) => e.currentTarget.select()} />
      </label>
      {#if onlyAdds}<p class="warn" role="status">This server cannot make such a token. An add-only token was made.</p>{/if}
      <p>Copy it now. It is not shown again.</p>
      <div class="row">
        <button class="btn primary" onclick={copy}><Copy size={14} /> Copy</button>
        <button class="btn" onclick={close}>Done</button>
      </div>
    </div>
  {:else if naming}
    <form onsubmit={create}>
      <label>
        <span>Name</span>
        <input class="input" bind:this={nameField} bind:value={name} maxlength="60" placeholder="For example: iPhone" autocomplete="off" />
      </label>
      <div class="scopes" role="group" aria-label="What the token can do">
        {#each SCOPES as s (s.id)}
          <button type="button" class={{ on: scope === s.id }} aria-pressed={scope === s.id} onclick={() => (scope = s.id)}><b>{s.name}</b><span>{s.text}</span></button>
        {/each}
      </div>
      {#if scope !== 'add'}<p class="warn" role="status">Whoever has this token can read everything in your library: documents, files, notes and highlights, and also the addresses of your feeds. A new password removes this token.</p>{/if}
      {#if error}<div class="err" role="alert">{error}</div>{/if}
      <div class="row">
        <button class="btn primary" disabled={busy || !name.trim()}>Make the token</button>
        <button type="button" class="btn" onclick={close}>Cancel</button>
      </div>
    </form>
  {:else}
    <div><button class="btn" bind:this={newButton} onclick={startNaming}>New token</button></div>
  {/if}
  {#if tokens.length}
    <ul>
      {#each tokens as t (t.id)}
        <li>
          <div class="about">
            <b>{t.name}</b>
            <span>{scopeName(t)} · <code>…{t.hint}</code> · created {new Date(t.created_at).toLocaleDateString()} · last used: {used(t)}</span>
          </div>
          <button class="btn" aria-label={`Revoke ${t.name}`} onclick={() => (revoking = t)}>Revoke</button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

{#if revoking}
  <ConfirmDialog title="Revoke the token" action="Revoke" danger onconfirm={revoke} onclose={() => (revoking = null)}>
    <p>What uses the token <b>{revoking.name}</b> (…{revoking.hint}) cannot use Margin any more. There is no undo.</p>
  </ConfirmDialog>
{/if}

<style>
  form,
  .made {
    display: grid;
    gap: 10px;
  }
  form {
    max-width: 420px;
  }
  .made {
    padding: 12px;
    border-radius: 10px;
    border: 1px solid var(--accent);
    background: var(--accent-soft);
  }
  .made p {
    margin: 0;
  }
  .made .input {
    font-family: var(--mono);
  }
  label {
    display: grid;
    gap: 6px;
    min-width: 0;
    color: var(--muted);
    font-size: 12.5px;
    overflow-wrap: anywhere;
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .scopes {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 8px;
  }
  .scopes button {
    display: grid;
    align-content: start;
    gap: 3px;
    padding: 12px 14px;
    text-align: left;
    border-radius: 10px;
    border: 1px solid var(--border-strong);
    background: var(--well);
  }
  .scopes button.on {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .scopes span {
    font-size: 12px;
    color: var(--muted);
  }
  .warn {
    margin: 0;
    color: var(--text);
  }
  .err {
    color: var(--danger);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    border: 1px solid var(--border);
    border-radius: 10px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 52px;
    padding: 8px 14px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  .about {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 2px;
    overflow-wrap: anywhere;
  }
  .about span {
    font-size: 12px;
    color: var(--muted);
  }
  code {
    font-family: var(--mono);
  }
</style>
