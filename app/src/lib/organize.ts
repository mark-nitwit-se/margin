import { KINDS, PROBLEMS } from './filter.ts';
import type { Doc, LogEntry, Organized, Topic } from './types';

/**
 * What a job outside the server wrote about the documents (`organize.rs`): the names for people, the rules for an edit by hand, the
 * log of a document in words, and the list of topics. Pure functions. Every text of a job is from a program that read pages of
 * strangers, so it is shown as text only, and where it cannot be taken for something that Margin says.
 */

/** The same limits as in `organize.rs`, in characters. */
export const MOST_SUMMARY = 2000;
export const MOST_NAME = 40;
export const MOST_DESCRIPTION = 200;
/** Topics of one document. */
export const MOST_TOPICS = 3;

/** As PostgreSQL and Rust count. `length` counts an emoji twice. */
export const characters = (text: string) => Array.from(text).length;

/** `how-to` as `How-to`. Also for a value that only a newer server knows. */
const inWords = (name: string) => name.charAt(0).toUpperCase() + name.slice(1);

export const kindName = (kind: string) => inWords(kind);
export const KIND_NAMES: [id: string, name: string][] = KINDS.map((k) => [k, kindName(k)]);

const PROBLEM_WORDS: Record<string, [word: string, sentence: string]> = {
  captcha: ['CAPTCHA', 'This page is a CAPTCHA check, not the document.'],
  paywall: ['Paywall', 'The rest of this document is behind a paywall.'],
  'not-found': ['Not found', 'This page says that the document is not there.'],
  empty: ['Empty', 'There is almost no text here.'],
  'wrong-format': ['Unreadable', 'The text of this document is not readable.'],
  duplicate: ['Duplicate', 'Another document in your library has the same content.'],
};
export const problemName = (problem: string) => (Object.hasOwn(PROBLEM_WORDS, problem) ? PROBLEM_WORDS[problem][0] : inWords(problem));
export const problemSentence = (problem: string) => (Object.hasOwn(PROBLEM_WORDS, problem) ? PROBLEM_WORDS[problem][1] : `There is a problem with this document: ${problem}.`);
export const PROBLEM_NAMES: [id: string, name: string][] = PROBLEMS.map((p) => [p, problemName(p)]);

/** `en` as `English`. A code that nobody knows stays as it is. */
export function languageName(code: string): string {
  try {
    return new Intl.DisplayNames('en', { type: 'language' }).of(code) ?? code;
  } catch {
    return code;
  }
}

/** A job or the user said something about this document. */
export const isOrganized = (d: Doc) => !!(d.summary || d.kind || d.language || d.problem || d.topics?.length);

// ---------------------------------------------------------------- an edit by hand

/** The fields of the dialog as the user types them. */
export interface OrganizeForm {
  summary: string;
  kind: string;
  language: string;
  problem: string;
  topics: string[];
}

export const formOf = (d: Doc): OrganizeForm => ({ summary: d.summary ?? '', kind: d.kind ?? '', language: d.language ?? '', problem: d.problem ?? '', topics: [...(d.topics ?? [])] });

/** Only the fields that the user changed, as the server takes them. An untouched one stays that of the job. */
export function organizeChanges(before: OrganizeForm, now: OrganizeForm): Partial<Organized> {
  const out: Partial<Organized> = {};
  for (const field of ['summary', 'kind', 'language', 'problem'] as const) {
    const value = field === 'language' ? now.language.trim().toLowerCase() : now[field].trim();
    if (value !== before[field].trim()) out[field] = value || null;
  }
  const topics = [...now.topics].sort();
  if (topics.join() !== [...before.topics].sort().join()) out.topics = topics;
  return out;
}

/** What is wrong with the changes, or nothing. The server has the same rules. */
export function organizeProblem({ summary, language, topics }: Partial<Organized>): string {
  if (summary && characters(summary) > MOST_SUMMARY) return 'The summary is too long. It can have 2,000 characters.';
  if (language && !/^[a-z]{2}$/.test(language)) return 'The language must be a code of two letters, such as en.';
  if (topics && topics.length > MOST_TOPICS) return `A document can have at most ${MOST_TOPICS} topics.`;
  return '';
}

/** A name as people type it, such as `AI / Coding agents`, in the form that a topic has. */
export const topicName = (typed: string) => typed.trim().toLowerCase().replace(/\s*\/\s*/g, '/').replace(/\s+/g, '-');

/** What is wrong with a new topic, or nothing. The same rules as on the server: `topic_cases.json` has the cases for both. */
export function topicProblem(name: string, description: string): string {
  const part = '[a-z0-9](?:[a-z0-9-]*[a-z0-9])?';
  if (name.length > MOST_NAME || !new RegExp(`^${part}(?:/${part})?$`).test(name))
    return `A topic has small letters a to z, digits and dashes, with at most one / for a topic inside another one, and at most ${MOST_NAME} characters. Such as ai/agents.`;
  if (characters(description.trim().replace(/\s+/g, ' ')) > MOST_DESCRIPTION) return `The description is too long. It can have ${MOST_DESCRIPTION} characters.`;
  return '';
}

/** Lines of "Add several" at most. */
export const MOST_LINES = 100;

/** A topic in the text of "Add several", with the number of its line. */
export interface TopicLine {
  line: number;
  name: string;
  description: string;
}

/**
 * The topics in a text with one on each line: the name, then ` — `, ` - ` or a tab, then the description. The description can be missing,
 * and an empty line means nothing. The first thing that is wrong comes back with the number of its line.
 */
export function readTopics(text: string): { topics: TopicLine[]; problem: string } {
  const topics: TopicLine[] = [];
  const wrong = (line: number, problem: string) => ({ topics: [], problem: `Line ${line}: ${problem}` });
  for (const [i, row] of text.split(/\r\n|\r|\n/).entries()) {
    const line = i + 1;
    if (!row.trim()) continue;
    if (topics.length === MOST_LINES) return wrong(line, `You can add at most ${MOST_LINES} topics at once.`);
    const [, typed, about] = /^(.*?)(?:\t|\s[—–-]+(?:\s|$))(.*)$/.exec(row) ?? [row, row, undefined];
    // `food bread and tea` would become one long name.
    if (about === undefined && /\s/.test(typed.trim().replace(/\s*\/\s*/g, '/'))) return wrong(line, 'Put a — between the name and the description. A name has dashes and no spaces.');
    const [name, description] = [topicName(typed), (about ?? '').trim().replace(/\s+/g, ' ')];
    const problem = topicProblem(name, description);
    if (problem) return wrong(line, problem);
    const same = topics.find((t) => t.name === name);
    if (same) return wrong(line, `${name} is on line ${same.line} already.`);
    topics.push({ line, name, description });
  }
  return { topics, problem: topics.length ? '' : 'Write one topic on each line.' };
}

/** What "Add several" did. */
export function addedSays(added: number, there: number): string {
  const kept = there ? `${there} ${there === 1 ? 'was' : 'were'} there already` : '';
  return added || !there ? [`Added ${added}`, kept].filter(Boolean).join(', ') : `Nothing new: ${kept}`;
}

// ---------------------------------------------------------------- the log

const FIELD_NAMES: Record<string, string> = { title: 'Title', summary: 'Summary', kind: 'Kind', language: 'Language', problem: 'Problem', topics: 'Topics' };
const FIELD_ORDER = Object.keys(FIELD_NAMES);
const fieldName = (field: string) => (Object.hasOwn(FIELD_NAMES, field) ? FIELD_NAMES[field] : field);

/** A value of the log for people, or nothing if there was none. */
function valueText(field: string, value: unknown): string {
  if (Array.isArray(value)) return value.join(', ');
  if (typeof value !== 'string') return '';
  if (!value) return '';
  return field === 'kind' ? kindName(value) : field === 'problem' ? problemName(value) : field === 'language' ? languageName(value) : value;
}

/** The fields that an entry changed, in the order of the reader. */
export function entryChanges({ before, after }: LogEntry): { field: string; name: string; before: string; after: string }[] {
  const place = (f: string) => (FIELD_ORDER.includes(f) ? FIELD_ORDER.indexOf(f) : FIELD_ORDER.length);
  return Object.keys(after)
    .sort((a, b) => place(a) - place(b))
    .map((field) => ({ field, name: fieldName(field), before: valueText(field, before[field]), after: valueText(field, after[field]) }));
}

/** Who made the change. The name of a token is from the user, and it goes with the token. */
export const entryBy = ({ by, token }: LogEntry) => (by === 'user' ? 'You' : (token ?? 'A token that is gone'));

const list = (fields: string[]) => fields.map((f) => fieldName(f).toLowerCase()).join(', ');

/** What an undo did, in words. */
export function undoSays(changed: string[], left: string[]): string {
  const kept = left.length ? `Not put back: ${list(left)}. There is a later change, or a topic is gone.` : '';
  if (!changed.length) return kept || 'There was nothing to put back.';
  return `Put back: ${list(changed)}. ${kept}`.trim();
}

// ---------------------------------------------------------------- the list of topics

/** A topic with those inside it. `topic` is null if only topics inside it exist, such as `ai/agents` without `ai`. */
export interface TopicGroup {
  name: string;
  topic: Topic | null;
  /** How many documents its list has: those of all topics in it, each once. Null if nobody knows. */
  total: number | null;
  children: Topic[];
}

const parentOf = (name: string) => name.split('/')[0];
const byName = (a: { name: string }, b: { name: string }) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);

/**
 * The topics by the part before the `/`. `totals` has the documents below each such part, from the copy on the device: a document can have
 * two topics of a group, so a sum of the counts would be too high.
 */
export function groupTopics(topics: Topic[], totals: ReadonlyMap<string, number> | null, sort: 'name' | 'count', find = ''): TopicGroup[] {
  const groups = new Map<string, TopicGroup>();
  for (const topic of [...topics].sort(byName)) {
    const name = parentOf(topic.name);
    const group = groups.get(name) ?? { name, topic: null, total: null, children: [] };
    if (topic.name === name) group.topic = topic;
    else group.children.push(topic);
    groups.set(name, group);
  }
  const wanted = find.trim().toLowerCase();
  const fits = (t: Topic | null) => !!t && (t.name.includes(wanted) || t.description.toLowerCase().includes(wanted));
  const out: TopicGroup[] = [];
  for (const group of groups.values()) {
    // The copy can be older than a new name, so it does not say 0 for a topic with documents.
    const used = [group.topic, ...group.children].some((t) => t?.count);
    group.total = group.children.length ? (totals?.get(group.name) ?? (used ? null : 0)) : (group.topic?.count ?? 0);
    const children = group.children.filter(fits);
    if (wanted && !children.length && !fits(group.topic) && !group.name.includes(wanted)) continue;
    out.push({ ...group, children: wanted ? children : group.children });
  }
  if (sort === 'count') {
    // Without the number, the largest topic in it is the least that it has.
    const size = (g: TopicGroup) => g.total ?? Math.max(g.topic?.count ?? 0, ...g.children.map((t) => t.count));
    out.sort((a, b) => size(b) - size(a) || byName(a, b));
    for (const g of out) g.children = [...g.children].sort((a, b) => b.count - a.count || byName(a, b));
  }
  return out;
}

/** The topics to offer for a document: those that fit what is typed, the names that begin with it first. */
export function offeredTopics(topics: Topic[], taken: string[], find: string): Topic[] {
  const wanted = find.trim().toLowerCase();
  const rank = (t: Topic) => (t.name.startsWith(wanted) ? 0 : t.name.includes(wanted) ? 1 : t.description.toLowerCase().includes(wanted) ? 2 : 3);
  return topics
    .filter((t) => !taken.includes(t.name) && rank(t) < 3)
    .sort((a, b) => rank(a) - rank(b) || byName(a, b));
}
