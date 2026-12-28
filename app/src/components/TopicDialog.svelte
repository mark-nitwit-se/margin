<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { api } from '../lib/api';
  import { addedSays, MOST_LINES, readTopics, topicName, topicProblem } from '../lib/organize';
  import { app, type TopicEditing } from '../lib/state.svelte';
  import TopicFields from './TopicFields.svelte';

  let { edit }: { edit: TopicEditing } = $props();
  // The property follows the state of the app, so it is null as soon as the dialog closes.
  const opened = untrack(() => edit);
  const { topic, first, inside } = opened;

  let name = $state(topic?.name ?? '');
  let description = $state(topic?.description ?? '');
  /** "Add several": one topic on each line. */
  let several = $state(false);
  let text = $state('');
  /** How far "Add several" is, while it runs. */
  let at = $state('');
  /** What "Add several" did. */
  let done = $state('');
  let busy = $state(false);
  let error = $state('');
  /** The server has something new, also if a later line failed. */
  let changed = false;
  let pressedBeside = false;
  let formEl: HTMLFormElement;

  function close(saved?: string) {
    // Not a dialog that opened after this one.
    if (app.topicEditing !== opened) return;
    app.topicEditing = null;
    opened.onclose(changed, saved);
  }

  /** Closes without saving. Not while a save runs: its answer can be an error. */
  const cancel = () => busy || close();

  async function toggleSeveral() {
    several = !several;
    error = done = '';
    if (!several) return;
    // What is there already goes along.
    if (!text && name.trim()) text = [topicName(name), description.trim()].filter(Boolean).join(' — ');
    await tick();
    formEl.querySelector('textarea')?.focus();
  }

  async function submit(e: Event) {
    e.preventDefault();
    if (busy) return;
    if (several) return addSeveral();
    name = topicName(name);
    const about = description.trim().replace(/\s+/g, ' ');
    error = topicProblem(name, about);
    if (error) return;
    busy = true;
    try {
      if (!topic) {
        await api.addTopic(name, about);
        changed = true;
      } else {
        const patch = { ...(name !== topic.name && { name }), ...(about !== topic.description && { description: about }) };
        if (Object.keys(patch).length) {
          await api.updateTopic(topic.name, patch);
          changed = true;
        }
      }
      close(name);
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
    }
  }

  const names = async () => new Set((await api.topics()).topics.map((t) => t.name));

  /** One after the other. After an error the text stays, and a second try leaves out those that are there by then. */
  async function addSeveral() {
    const { topics, problem } = readTopics(text);
    done = '';
    error = problem;
    if (error) return;
    busy = true;
    let [added, there] = [0, 0];
    try {
      const known = await names();
      for (const [i, t] of topics.entries()) {
        // After a sign-out the rest must not go to the next user.
        if (app.topicEditing !== opened) return;
        at = `Adding ${i + 1} of ${topics.length}…`;
        if (known.has(t.name)) {
          there++;
          continue;
        }
        try {
          await api.addTopic(t.name, t.description);
          changed = true;
          added++;
        } catch (err) {
          // Another device can have made it since, or the first answer was lost.
          if (await names().then((now) => now.has(t.name), () => false)) {
            changed = true;
            there++;
            continue;
          }
          throw new Error(`Line ${t.line}: ${(err as Error).message}${added ? ` ${addedSays(added, there)} before it.` : ''}`);
        }
      }
      done = `${addedSays(added, there)}.`;
      text = '';
    } catch (err) {
      error = (err as Error).message;
    } finally {
      busy = false;
      at = '';
    }
    await tick();
    formEl?.querySelector<HTMLElement>(done ? '.cancel' : 'textarea')?.focus();
  }

  function onKey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === 'Escape') cancel();
    else if (several && e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      formEl.requestSubmit();
    }
  }
</script>

<svelte:window onkeydown={onKey} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div
  class="overlay"
  onmousedown={(e) => (pressedBeside = e.target === e.currentTarget)}
  onclick={(e) => e.target === e.currentTarget && pressedBeside && cancel()}
>
  <!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role: the dialog is the form, so that Enter in a field sends it -->
  <form class="dialog" bind:this={formEl} onsubmit={submit} role="dialog" aria-modal="true" aria-labelledby="topic-heading">
    <h2 id="topic-heading">{topic ? 'Edit topic' : several ? 'Add several topics' : 'New topic'}</h2>
    {#if several}
      <label>
        <span class="eyebrow">One topic on each line</span>
        <textarea class="input" rows="9" bind:value={text} disabled={busy} placeholder={'software — Programming, tools and how to build programs\nhome — Food, repairs, garden and family'} autocapitalize="off" spellcheck="false"></textarea>
      </label>
      <p>The name, a dash with a space on both sides, and what belongs in the topic. At most {MOST_LINES} lines.</p>
      {#if at || done}<p class="done" role="status">{at || done}</p>{/if}
    {:else}
      <TopicFields bind:name bind:description {first} />
    {/if}
    {#if topic && inside}<p>The {inside === 1 ? 'topic' : `${inside} topics`} inside it {inside === 1 ? 'keeps its' : 'keep their'} name.</p>{/if}
    {#if error}<div class="err" role="alert">{error}</div>{/if}
    <div class="row">
      {#if !topic}<button type="button" class="btn other" disabled={busy} onclick={toggleSeveral}>{several ? 'Add one' : 'Add several'}</button>{/if}
      <button type="button" class="btn cancel" disabled={busy} onclick={cancel}>{done ? 'Close' : 'Cancel'}</button>
      <button class="btn primary" disabled={busy || !(several ? text : name).trim()}>{busy ? 'Saving…' : several ? 'Add' : 'Save'}</button>
    </div>
  </form>
</div>

<style>
  .dialog {
    width: min(460px, calc(100vw - 40px));
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    padding: 20px;
  }
  h2,
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  label {
    display: grid;
    gap: 7px;
  }
  h2 {
    font-size: 16px;
  }
  p {
    color: var(--muted);
  }
  .done {
    color: var(--text);
  }
  .err {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .other {
    margin-right: auto;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
