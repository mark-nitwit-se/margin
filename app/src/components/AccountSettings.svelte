<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Device } from '../lib/types';
  import { relativeDate } from '../lib/util';
  import ApiTokens from './ApiTokens.svelte';
  import OrganizeSettings from './OrganizeSettings.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import PasswordInput from './PasswordInput.svelte';

  let name = $state(app.user?.name ?? '');
  let current = $state('');
  let fresh = $state('');
  let passwordError = $state('');
  let busy = $state(false);
  let devices = $state<Device[]>([]);
  let deleting = $state(false);
  let deletePassword = $state('');

  const others = $derived(devices.filter((d) => !d.current).length);

  onMount(loadDevices);

  async function loadDevices() {
    try {
      devices = await api.devices();
    } catch (e) {
      app.error(e);
    }
  }

  async function saveName(e: Event) {
    e.preventDefault();
    try {
      app.user = await api.rename(name);
      name = app.user.name;
      app.toast('Name saved');
    } catch (err) {
      app.error(err);
    }
  }

  async function savePassword(e: Event) {
    e.preventDefault();
    if (busy) return;
    busy = true;
    passwordError = '';
    try {
      await api.changePassword(current, fresh);
      current = fresh = '';
      app.toast('Password changed. Your other devices are signed out.');
      await loadDevices();
    } catch (err) {
      passwordError = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  async function end(device: Device) {
    try {
      await api.endDevice(device.id);
      app.toast('Signed out on that device');
      await loadDevices();
    } catch (e) {
      app.error(e);
    }
  }

  async function endOthers() {
    try {
      await api.endOtherDevices();
      app.toast('Signed out everywhere else');
      await loadDevices();
    } catch (e) {
      app.error(e);
    }
  }

  async function deleteAccount() {
    await api.deleteMe(deletePassword);
    await app.signOut();
    app.notice = 'Your account and your library are deleted.';
  }

  const used = (d: Device) => {
    const when = relativeDate(d.last_used_at);
    return when === 'now' ? 'Used a moment ago' : `Last used ${when}${/^\d+[mhd]$/.test(when) ? ' ago' : ''}`;
  };
</script>

<section>
  <div class="eyebrow">Profile</div>
  <form class="line" onsubmit={saveName}>
    <label class="grow">
      <span>Name</span>
      <input class="input" bind:value={name} required maxlength="100" autocomplete="name" />
    </label>
    <label class="grow">
      <span>Email address</span>
      <input class="input" value={app.user?.email} readonly tabindex="-1" />
    </label>
    <button class="btn" disabled={!name.trim() || name.trim() === app.user?.name}>Save</button>
  </form>
  <p>{app.isAdmin ? 'You are an administrator of this server.' : 'You are a member of this server.'}</p>
  <div><button class="btn" onclick={() => app.askSignOut()}>Sign out</button></div>
</section>

<section>
  <div class="eyebrow">Password</div>
  <form class="password" onsubmit={savePassword}>
    <!-- Lets a password manager know which account this is for. -->
    <input type="text" hidden autocomplete="username" value={app.user?.email} />
    <PasswordInput bind:value={current} label="Current password" />
    <PasswordInput bind:value={fresh} label="New password" fresh />
    {#if passwordError}<div class="err" role="alert">{passwordError}</div>{/if}
    <div class="line"><button class="btn" disabled={busy || !current || !fresh}>Change the password</button><span class="dim">This signs out your other devices.</span></div>
  </form>
</section>

<section>
  <div class="eyebrow">Devices</div>
  <p>Where you are signed in. A device that is not used for 90 days is signed out.</p>
  <ul>
    {#each devices as d (d.id)}
      <li>
        <div class="grow">
          <b>{d.device}</b>
          <span>{d.current ? 'This device' : used(d)} · signed in {new Date(d.created_at).toLocaleDateString()}</span>
        </div>
        {#if !d.current}<button class="btn" onclick={() => end(d)}>Sign out</button>{/if}
      </li>
    {/each}
  </ul>
  {#if others}<div><button class="btn" onclick={endOthers}>Sign out everywhere else</button></div>{/if}
</section>

<ApiTokens />

<OrganizeSettings />

<section>
  <div class="eyebrow">Delete my account</div>
  <p>This deletes your account, your documents, highlights, feeds and uploaded files. Nobody can bring them back.</p>
  <div><button class="btn danger" onclick={() => ((deletePassword = ''), (deleting = true))}>Delete my account</button></div>
</section>

{#if deleting}
  <ConfirmDialog title="Delete your account" action="Delete everything" danger onconfirm={deleteAccount} onclose={() => (deleting = false)}>
    <p>Your account and your whole library will be deleted. There is no undo.</p>
    <PasswordInput bind:value={deletePassword} label="Your password" />
  </ConfirmDialog>
{/if}

<style>
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: 10px;
  }
  .line .btn {
    height: 34px;
  }
  label {
    display: grid;
    gap: 6px;
    color: var(--muted);
    font-size: 12.5px;
  }
  .grow {
    flex: 1;
    min-width: 180px;
  }
  input[readonly] {
    color: var(--muted);
  }
  .password {
    display: grid;
    gap: 12px;
    max-width: 420px;
  }
  .password .line {
    align-items: center;
    flex-wrap: nowrap;
  }
  .dim {
    font-size: 12px;
    color: var(--faint);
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
  li .grow {
    display: grid;
    gap: 2px;
  }
  li span {
    font-size: 12px;
    color: var(--muted);
  }
  @media (max-width: 760px) {
    .grow {
      min-width: 0;
    }
    .password .line {
      flex-wrap: wrap;
    }
  }
</style>
