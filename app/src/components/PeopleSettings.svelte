<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '../lib/api';
  import { app } from '../lib/state.svelte';
  import type { Invite, Person, Role } from '../lib/types';
  import { accountLink, fileSize, relativeDate } from '../lib/util';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import ShareLink from './ShareLink.svelte';

  let people = $state<Person[]>([]);
  let invites = $state<Invite[]>([]);
  let registrationOpen = $state(false);
  let loaded = $state(false);

  let email = $state('');
  let role = $state<Role>('member');
  let inviteLink = $state('');
  let inviteId = $state('');

  /** The person whose actions are open. */
  let openId = $state('');
  let resetLink = $state('');
  let deleting = $state<Person | null>(null);

  onMount(load);

  async function load() {
    try {
      const [p, i, s] = await Promise.all([api.people(), api.invites(), api.serverSettings()]);
      people = p;
      invites = i;
      registrationOpen = s.registration_open;
      loaded = true;
    } catch (e) {
      app.error(e);
    }
  }

  async function invite(e: Event) {
    e.preventDefault();
    try {
      const made = await api.invite(email.trim(), role);
      inviteLink = accountLink(app.server, 'invite', made.token);
      inviteId = made.id;
      email = '';
      role = 'member';
      await load();
    } catch (err) {
      app.error(err);
    }
  }

  async function removeInvite(i: Invite) {
    try {
      await api.removeInvite(i.id);
      if (i.id === inviteId) inviteLink = '';
      app.toast('Invitation removed');
    } catch (e) {
      app.error(e);
    }
    await load();
  }

  async function change(p: Person, patch: { role?: Role; disabled?: boolean }, done: string) {
    resetLink = '';
    try {
      await api.updatePerson(p.id, patch);
      app.toast(done);
      if (p.you && patch.role) {
        app.user = await api.me();
        app.navigate({ kind: 'settings', tab: 'account' });
        return;
      }
    } catch (e) {
      app.error(e);
    }
    await load();
  }

  async function makeResetLink(p: Person) {
    try {
      resetLink = accountLink(app.server, 'reset', (await api.resetLink(p.id)).token);
    } catch (e) {
      app.error(e);
    }
  }

  async function setRegistration(open: boolean) {
    try {
      registrationOpen = (await api.saveServerSettings({ registration_open: open })).registration_open;
    } catch (e) {
      app.error(e);
      await load();
    }
  }

  function toggle(p: Person) {
    openId = openId === p.id ? '' : p.id;
    resetLink = '';
  }

  const ago = (iso: string | null) => {
    if (!iso) return 'Never';
    const d = relativeDate(iso);
    return d === 'now' ? 'Just now' : /^\d+[mhd]$/.test(d) ? `${d} ago` : d;
  };
</script>

<section>
  <div class="eyebrow">Invite someone</div>
  <p>Make a link and send it to one person. They choose their own password and get a library of their own. A link works once, for 7 days.</p>
  <form class="line" onsubmit={invite}>
    <label class="grow">
      <span>Email address (optional)</span>
      <input class="input" type="email" bind:value={email} placeholder="Leave empty to let them choose" autocomplete="off" spellcheck="false" />
    </label>
    <label>
      <span>Role</span>
      <select class="input" bind:value={role}>
        <option value="member">Member</option>
        <option value="admin">Administrator</option>
      </select>
    </label>
    <button class="btn primary">Make an invitation link</button>
  </form>
  {#if inviteLink}<ShareLink link={inviteLink} note="This is the invitation link." />{/if}
  {#if invites.length}
    <ul>
      {#each invites as i (i.id)}
        <li>
          <div class="grow">
            <b>{i.email ?? 'Anyone with the link'}</b>
            <span>{i.role === 'admin' ? 'Administrator' : 'Member'} · made by {i.created_by} · works until {new Date(i.expires_at).toLocaleDateString()}</span>
          </div>
          <button class="btn" onclick={() => removeInvite(i)}>Remove</button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<section>
  <div class="eyebrow">People</div>
  <p>You manage accounts here. You cannot open the library of someone else. A reset link lets its holder sign in as that person, so give it only to them.</p>
  {#if loaded}
    <ul class="people">
      <li class="head"><span class="grow">Name</span><span class="col">Last active</span><span class="col">Documents</span><span class="col">Files</span><span class="act"></span></li>
      {#each people as p (p.id)}
        <li class={{ off: p.disabled }}>
          <div class="grow">
            <b>
              {p.name}
              {#if p.you}<span class="tag">You</span>{/if}
              {#if p.role === 'admin'}<span class="tag accent">Administrator</span>{/if}
              {#if p.disabled}<span class="tag red">Turned off</span>{/if}
            </b>
            <span>{p.email} · joined {new Date(p.created_at).toLocaleDateString()}</span>
          </div>
          <span class="col" data-label="Last active">{ago(p.last_active_at)}</span>
          <span class="col" data-label="Documents">{p.documents.toLocaleString()}</span>
          <span class="col" data-label="Files">{p.storage ? fileSize(p.storage) : '–'}</span>
          <span class="act"><button class="btn" aria-expanded={openId === p.id} aria-label={`Manage ${p.name}`} onclick={() => toggle(p)}>{openId === p.id ? 'Close' : 'Manage'}</button></span>
        </li>
        {#if openId === p.id}
          <li class="actions">
            <div class="line">
              {#if p.role === 'admin'}
                <button class="btn" onclick={() => change(p, { role: 'member' }, `${p.name} is a member now`)}>Make a member</button>
              {:else}
                <button class="btn" onclick={() => change(p, { role: 'admin' }, `${p.name} is an administrator now`)}>Make an administrator</button>
              {/if}
              {#if !p.disabled && (p.you || p.role !== 'admin')}<button class="btn" onclick={() => makeResetLink(p)}>Make a password reset link</button>{/if}
              {#if !p.you}
                {#if p.disabled}
                  <button class="btn" onclick={() => change(p, { disabled: false }, `${p.name} can sign in again`)}>Turn the account on</button>
                {:else}
                  <button class="btn" onclick={() => change(p, { disabled: true }, `${p.name} is signed out and cannot sign in`)}>Turn the account off</button>
                {/if}
                <button class="btn danger" onclick={() => (deleting = p)}>Delete</button>
              {/if}
            </div>
            {#if resetLink}<ShareLink link={resetLink} note={`With this link ${p.name} chooses a new password. It works once, for 24 hours.`} />{/if}
          </li>
        {/if}
      {/each}
    </ul>
  {/if}
</section>

<section>
  <div class="eyebrow">Open registration</div>
  <label class="toggle">
    <input type="checkbox" checked={registrationOpen} disabled={!loaded} onchange={(e) => setRegistration(e.currentTarget.checked)} />
    Let anyone who can reach this server make an account
  </label>
  <p>Leave this off for a home server. People then need an invitation.</p>
</section>

{#if deleting}
  <ConfirmDialog
    title={`Delete ${deleting.name}`}
    action="Delete the user"
    typed={deleting.email}
    danger
    onconfirm={async () => {
      const p = deleting!;
      await api.removePerson(p.id);
      app.toast(`${p.name} is deleted`);
      openId = '';
      await load();
    }}
    onclose={() => (deleting = null)}
  >
    <p>
      This deletes the account with {deleting.documents === 1 ? '1 document' : `${deleting.documents.toLocaleString()} documents`}, all highlights, feeds and uploaded files. There
      is no undo. To keep the library, turn the account off instead.
    </p>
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
    min-width: 0;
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
    min-height: 54px;
    padding: 8px 14px;
  }
  li + li {
    border-top: 1px solid var(--border);
  }
  li div.grow {
    display: grid;
    gap: 3px;
  }
  li div.grow > span {
    font-size: 12px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  b {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    overflow-wrap: anywhere;
  }
  .head {
    min-height: 32px;
    padding: 0 14px;
    font-size: 11.5px;
    color: var(--faint);
  }
  .col {
    width: 86px;
    text-align: right;
    font-size: 12.5px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .head .col {
    font-size: 11.5px;
    color: var(--faint);
  }
  .act {
    width: 84px;
    text-align: right;
  }
  .off b,
  .off .col {
    color: var(--faint);
  }
  li.actions {
    display: grid;
    background: rgba(4, 9, 16, 0.35);
  }
  .tag {
    padding: 1px 7px;
    border-radius: 999px;
    font-size: 10.5px;
    font-weight: 650;
    color: var(--muted);
    background: rgba(125, 170, 215, 0.12);
  }
  .tag.accent {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .tag.red {
    color: var(--danger);
    background: rgba(255, 107, 107, 0.13);
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: inherit;
    color: var(--text);
  }
  .toggle input {
    accent-color: var(--accent);
  }
  /* The columns leave no room for the name, so they go below it. */
  @media (max-width: 1050px) {
    .head {
      display: none;
    }
    .head + li {
      border-top: 0;
    }
    .people li {
      flex-wrap: wrap;
      gap: 4px 14px;
    }
    .people li:not(.actions) > .grow {
      flex-basis: calc(100% - 110px);
    }
    .act {
      width: auto;
    }
    .col {
      order: 1;
      width: auto;
      font-size: 12px;
    }
    .col::before {
      content: attr(data-label) ' ';
      color: var(--faint);
    }
  }
</style>
