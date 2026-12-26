<script lang="ts">
  import { onMount } from 'svelte';
  import { api, isSessionError } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import { deviceName } from '../lib/util';
  import type { SignedIn } from '../lib/types';
  import AuthCard from './AuthCard.svelte';
  import PasswordInput from './PasswordInput.svelte';

  // The parent makes this component again for each screen, so these do not change.
  const link = app.link;
  const mode = app.screen === 'link' ? link!.kind : (app.screen as 'setup' | 'signIn' | 'register');

  let setupToken = $state('');
  let email = $state(link?.email ?? '');
  let name = $state('');
  let password = $state('');
  let busy = $state(false);
  let error = $state('');
  let first = $state<HTMLInputElement>();
  let passwordInput = $state<HTMLInputElement>();

  onMount(() => (first ?? passwordInput)?.focus());

  function request(): Promise<SignedIn> {
    const device = deviceName();
    switch (mode) {
      case 'setup':
        return api.setup({ setup_token: setupToken, email, name, password, device });
      case 'signIn':
        return api.signIn({ email, password, device });
      case 'register':
        return api.register({ email, name, password, device });
      case 'invite':
        return api.acceptInvite({ token: link!.token, email, name, password, device });
      case 'reset':
        return api.resetPassword({ token: link!.token, password, device });
    }
  }

  async function submit() {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await app.signIn(request());
    } catch (e) {
      // A wrong password is a 401 too, but there was no session that could end.
      error = isSessionError(e) && mode !== 'signIn' ? '' : (e as Error).message;
      if (mode === 'signIn') passwordInput?.select();
    } finally {
      busy = false;
    }
  }

  const texts = {
    setup: { title: 'Set up this server', button: 'Create the account' },
    signIn: { title: 'Sign in', button: 'Sign in' },
    register: { title: 'Create an account', button: 'Create the account' },
    invite: { title: 'Create your account', button: 'Create the account' },
    reset: { title: 'Choose a new password', button: 'Save and sign in' },
  }[mode];
</script>

{#snippet serverFoot()}
  <span>{app.server.replace(/^https?:\/\//, '')}</span>
  <button type="button" class="link" onclick={() => app.changeServer()}>Use a different server</button>
{/snippet}

<AuthCard onsubmit={submit}>
  <h1>{texts.title}</h1>
  {#if mode === 'setup'}
    <p>
      Nobody has an account here yet. Yours is the first one, and it can manage the server. The setup token is the value of
      <code>MARGIN_SETUP_TOKEN</code> in the settings of the server. If that is not set, the server shows a token in its log when it starts.
    </p>
    <label>
      <span class="eyebrow">Setup token</span>
      <input class="input" bind:this={first} bind:value={setupToken} required autocomplete="off" spellcheck="false" autocapitalize="off" />
    </label>
  {:else if mode === 'invite'}
    <p>{link?.name} invited you to a Margin server. You get a library of your own, which the others on the server do not see.</p>
  {:else if mode === 'reset'}
    <p>This is for the account of {link?.name}. All devices that are signed in to it are signed out.</p>
  {/if}

  {#if app.notice && !error}<div class="notice" role="status">{app.notice}</div>{/if}

  {#if mode === 'setup' || mode === 'register' || mode === 'invite'}
    <label>
      <span class="eyebrow">Your name</span>
      {#if mode === 'setup'}
        <input class="input" bind:value={name} required maxlength="100" autocomplete="name" />
      {:else}
        <input class="input" bind:this={first} bind:value={name} required maxlength="100" autocomplete="name" />
      {/if}
    </label>
  {/if}
  <label>
    <span class="eyebrow">Email address</span>
    {#if mode === 'signIn'}
      <input class="input" type="email" bind:this={first} bind:value={email} required autocomplete="username" spellcheck="false" autocapitalize="off" />
    {:else}
      <input class="input" type="email" bind:value={email} required readonly={!!link?.email} autocomplete="username" spellcheck="false" autocapitalize="off" />
    {/if}
  </label>
  <PasswordInput bind:value={password} bind:input={passwordInput} label={mode === 'reset' ? 'New password' : 'Password'} fresh={mode !== 'signIn'} />

  {#if error}<div class="err" role="alert">{error}</div>{/if}
  <button class="btn primary" disabled={busy}>{busy ? 'One moment…' : texts.button}</button>

  <div class="foot">
    {#if mode === 'signIn'}
      {#if app.registrationOpen}
        <button type="button" class="link" onclick={() => ((app.notice = ''), (app.screen = 'register'))}>Create an account</button>
      {/if}
      <span>Forgot your password? Ask the administrator of the server for a reset link.</span>
      {@render serverFoot()}
    {:else if mode === 'register'}
      <button type="button" class="link" onclick={() => (app.screen = 'signIn')}>I have an account</button>
    {:else if mode === 'setup'}
      {@render serverFoot()}
    {:else}
      <button type="button" class="link" onclick={() => app.leaveLink()}>Do not use this link</button>
    {/if}
  </div>
</AuthCard>

<style>
  code {
    font-family: var(--mono);
    font-size: 12px;
    color: var(--text);
  }
  input[readonly] {
    color: var(--muted);
  }
</style>
