import { markdownQuote, markdownTags, notebookMarkdown, pageLabel } from './highlight.ts';
import type { Doc, Highlight } from './types';

/**
 * The template of the user for the Markdown of a Notebook. The server does the same for the export of all highlights:
 * `notebook/src/template.rs`, and `from_template` in `lib.rs` beside it for the values. `notebook/src/template_cases.json` has the cases for the tests
 * of both. Change both together. The language is explained in `template.rs`.
 */

const DOCUMENT = ['title', 'author', 'url', 'site', 'saved', 'published', 'tags', 'note', 'count'] as const;
const HIGHLIGHT = ['text', 'quote', 'note', 'tags', 'color', 'page', 'created'] as const;

/** The longest template, as `length` counts it. */
export const MAX_TEMPLATE = 8000;
/** The longest text of one document, in bytes. */
const MAX_OUTPUT = 2_000_000;

type DocumentValues = Record<(typeof DOCUMENT)[number], string>;
type HighlightValues = Record<(typeof HIGHLIGHT)[number], string>;

type Value = { of: 'document'; name: keyof DocumentValues } | { of: 'highlight'; name: keyof HighlightValues };

type Step =
  | { kind: 'text'; text: string }
  | { kind: 'value'; value: Value }
  /** Goes on at the step `end` if the value is empty, or if it is not and `inverted`. */
  | { kind: 'if'; value: Value; inverted: boolean; end: number }
  /** The steps up to `end` for each highlight. */
  | { kind: 'each'; end: number }
  /** Back to the step after the `each` at `start`, if there is one more highlight. */
  | { kind: 'next'; start: number }
  | { kind: 'ifNone'; end: number };

/** What is wrong, and where. The line and the position in it count from 1, in characters. */
export interface TemplateProblem {
  line: number;
  position: number;
  message: string;
}

/** The built-in format, for a user who wants to start with it. It gives exactly the text of `notebookMarkdown`. */
export const BUILT_IN_TEMPLATE = `# {{title}}

{{#url}}
Source: {{url}}

{{/url}}
{{#note}}
{{note}}

{{/note}}
{{#highlights}}
{{quote}}

{{#note}}
{{note}}

{{/note}}
{{#tags}}
{{tags}}

{{/tags}}
{{/highlights}}
`;

class Mistake extends Error {
  at: number;
  constructor(at: number, message: string) {
    super(message);
    this.at = at;
  }
}

const trim = (text: string) => text.replace(/^[ \t]+|[ \t]+$/g, '');
const blank = (text: string) => /^[ \t]*$/.test(text);

/** A name in a message. */
function short(name: string): string {
  const chars = Array.from(name);
  return chars.length > 40 ? `${chars.slice(0, 40).join('')}…` : name;
}

/** All line ends as `\n`. A template is measured and read in this form. */
export const unixLines = (source: string) => source.replace(/\r\n?/g, '\n');

/** No template: the built-in format. `trim` does not take the same characters here and on the server (`is_blank` in `template.rs`). */
export const isBlank = (source: string) => /^[\s\u0085]*$/.test(source);

function parse(source: string): Step[] {
  if (source.length > MAX_TEMPLATE) throw new Mistake(0, `The template is longer than ${MAX_TEMPLATE} characters.`);
  const steps: Step[] = [];
  const open: { name: string; step: number; at: number }[] = [];
  // Everything before this is in the steps.
  let from = 0;
  for (let at = source.indexOf('{{'); at >= 0; at = source.indexOf('{{', from)) {
    const marks = source.startsWith('{{{', at) ? 3 : 2;
    const [begins, ends] = ['{{{'.slice(0, marks), '}}}'.slice(0, marks)];
    const end = source.indexOf(ends, at + marks);
    const inner = source.slice(at + marks, end);
    if (end < 0 || /[{}\n]/.test(inner)) throw new Mistake(at, `This "${begins}" has no "${ends}" after its name.`);
    const tag = trim(inner);
    let next = end + marks;
    const inHighlights = open.some((s) => steps[s.step].kind === 'each');
    const find = (name: string): Value | null => {
      if (inHighlights && (HIGHLIGHT as readonly string[]).includes(name)) return { of: 'highlight', name: name as keyof HighlightValues };
      return (DOCUMENT as readonly string[]).includes(name) ? { of: 'document', name: name as keyof DocumentValues } : null;
    };
    const kind = marks === 2 && /^[#^/]/.test(tag) ? tag[0] : null;
    if (!kind) {
      const value = find(tag);
      steps.push({ kind: 'text', text: source.slice(from, at) });
      if (value) steps.push({ kind: 'value', value });
      from = next;
      continue;
    }
    // Alone on its line: the line goes.
    const line = source.lastIndexOf('\n', at) + 1;
    const newline = source.indexOf('\n', next);
    const lineEnd = newline < 0 ? source.length : newline;
    let textEnd = at;
    if (blank(source.slice(line, at)) && blank(source.slice(next, lineEnd))) {
      textEnd = Math.max(line, from);
      next = Math.min(lineEnd + 1, source.length);
    }
    steps.push({ kind: 'text', text: source.slice(from, textEnd) });
    from = next;
    const name = trim(tag.slice(1));
    if (kind === '/') {
      const section = open.pop();
      if (!section) throw new Mistake(at, `"{{/${short(name)}}}" ends a section that did not begin.`);
      if (section.name !== name) throw new Mistake(at, `"{{/${short(name)}}}" is here, but the section "${short(section.name)}" is still open.`);
      const first = steps[section.step];
      if (first.kind === 'each') steps.push({ kind: 'next', start: section.step });
      if ('end' in first) first.end = steps.length;
      continue;
    }
    const inverted = kind === '^';
    const value = find(name);
    open.push({ name, step: steps.length, at });
    if (name === 'highlights') {
      if (inHighlights) throw new Mistake(at, 'A section "highlights" cannot be inside another one.');
      steps.push({ kind: inverted ? 'ifNone' : 'each', end: 0 });
    } else if (value) steps.push({ kind: 'if', value, inverted, end: 0 });
    else if ((HIGHLIGHT as readonly string[]).includes(name)) throw new Mistake(at, `The section "${name}" works only inside "highlights".`);
    else throw new Mistake(at, `There is no section with the name "${short(name)}".`);
  }
  const last = open.at(-1);
  if (last) throw new Mistake(last.at, `The section "${last.name}" has no "{{/${last.name}}}".`);
  steps.push({ kind: 'text', text: source.slice(from) });
  return steps;
}

/** Null if the text has more than `limit` bytes. */
function render(steps: Step[], document: DocumentValues, highlights: HighlightValues[], limit: number): string | null {
  const out: string[] = [];
  const encoder = new TextEncoder();
  let [length, current] = [0, 0];
  const valueOf = (v: Value) => (v.of === 'document' ? document[v.name] : highlights[current][v.name]);
  for (let i = 0; i < steps.length; ) {
    const step = steps[i++];
    if (step.kind === 'text' || step.kind === 'value') {
      const text = step.kind === 'text' ? step.text : valueOf(step.value);
      length += encoder.encode(text).length;
      if (length > limit) return null;
      out.push(text);
    } else if (step.kind === 'if') {
      const text = valueOf(step.value);
      // No highlights is nothing too.
      const empty = !text || (step.value.name === 'count' && text === '0');
      if (empty !== step.inverted) i = step.end;
    } else if (step.kind === 'each') {
      current = 0;
      if (!highlights.length) i = step.end;
    } else if (step.kind === 'next') {
      if (++current < highlights.length) i = step.start + 1;
    } else if (highlights.length) i = step.end;
  }
  return out.join('');
}

export type NotebookDoc = Pick<Doc, 'title' | 'author' | 'url' | 'site_name' | 'saved_at' | 'published_at' | 'tags' | 'note'>;
export type NotebookHighlight = Pick<Highlight, 'text' | 'note' | 'tags' | 'color' | 'page' | 'text_page' | 'image' | 'created_at'>;

/** The first mistake in a template, or null. */
export function templateProblem(template: string): TemplateProblem | null {
  const source = unixLines(template);
  try {
    parse(source);
    return null;
  } catch (e) {
    if (!(e instanceof Mistake)) throw e;
    const before = source.slice(0, e.at).split('\n');
    return { line: before.length, position: Array.from(before.at(-1)!).length + 1, message: e.message };
  }
}

/** The Notebook in the format of a template without mistakes. Null if it is longer than `limit`. */
export function notebookFromTemplate(template: string, d: NotebookDoc, highlights: NotebookHighlight[], limit = MAX_OUTPUT): string | null {
  // The times are in UTC here, as on the server.
  const day = (time: string) => time.slice(0, 10);
  const published = d.published_at ?? '';
  const document: DocumentValues = {
    title: d.title,
    author: d.author ?? '',
    url: d.url ?? '',
    site: d.site_name ?? '',
    saved: day(d.saved_at),
    // A page or a feed can give anything as its date. Only the day of a date that looks like one.
    published: /^\d{4}-\d\d-\d\d/.exec(published)?.[0] ?? published,
    tags: markdownTags(d.tags),
    note: d.note ?? '',
    count: String(highlights.length),
  };
  const marks = highlights.map(
    (h): HighlightValues => ({ text: h.text, quote: markdownQuote(h), note: h.note ?? '', tags: markdownTags(h.tags), color: h.color, page: pageLabel(h), created: day(h.created_at) }),
  );
  return render(parse(unixLines(template)), document, marks, limit);
}

/** The Notebook in the format of the user, or in the built-in one if there is no template or if it does not work. Then `failed` says so. */
export function notebook(template: string, d: NotebookDoc, highlights: NotebookHighlight[]): { text: string; failed: boolean } {
  const own = !isBlank(template) ? !templateProblem(template) && notebookFromTemplate(template, d, highlights) : null;
  if (typeof own === 'string') return { text: own, failed: false };
  return { text: notebookMarkdown(d.title, d.url, d.note, highlights), failed: !isBlank(template) };
}
