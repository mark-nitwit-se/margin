import { furthestOf } from './syncrules.ts';
import type { Doc } from './types';

/**
 * The query language of filtered views on the device, for lists without a connection. The server has the same language in
 * `filter.rs`, and both are tested with `server/src/filter_cases.json`. A change here needs the same change there and a case
 * in that file.
 *
 * A term gives true, false or null, as in SQL: a document without an author does not match `author:x`, and also not
 * `NOT author:x`.
 */

/** The query is not valid. The message is the one that the server gives. */
export class QueryError extends Error {}

/** The query is valid, but only the server has what it asks for: `import`, `organized`, `organize_version` and the dates of `published`. */
export class NeedsServer extends Error {
  constructor() {
    super('This view needs a connection.');
  }
}

/** The same lists as in `organize.rs`. The tests of both compare them with `organize_cases.json`. */
export const KINDS = ['essay', 'how-to', 'reference', 'paper', 'book', 'news', 'project', 'digest', 'story', 'recipe', 'discussion', 'other'];
export const PROBLEMS = ['captcha', 'paywall', 'not-found', 'empty', 'wrong-format', 'duplicate'];

type Answer = boolean | null;
type Test = (doc: Doc) => Answer;
type Tok = { kind: '(' | ')' | 'and' | 'or' | 'not' } | { kind: 'term'; field: string; op: string; value: string };

/** What Rust calls whitespace. `\s` is a little different. */
const SPACE = /[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]/;

function tokenize(input: string): Tok[] {
  const chars = [...input];
  const toks: Tok[] = [];
  let i = 0;
  while (i < chars.length) {
    const c = chars[i];
    if (SPACE.test(c)) i++;
    else if (c === '(' || c === ')') {
      toks.push({ kind: c });
      i++;
    } else {
      let key = '';
      let value = '';
      let colon = false;
      let quoted = false;
      while (i < chars.length) {
        const c = chars[i];
        if (c === '"') {
          quoted = true;
          const end = chars.indexOf('"', i + 1);
          if (end < 0) throw new QueryError('a quote is not closed');
          const text = chars.slice(i + 1, end).join('');
          if (colon) value += text;
          else key += text;
          i = end + 1;
          continue;
        }
        if (SPACE.test(c) || c === '(' || c === ')') break;
        if (c === ':' && !colon) colon = true;
        else if (colon) value += c;
        else key += c;
        i++;
      }
      if (colon) {
        if (!value && !quoted) throw new QueryError(`"${key}:" has no value`);
        key = key.toLowerCase();
        const at = key.indexOf('__');
        toks.push({ kind: 'term', field: at < 0 ? key : key.slice(0, at), op: at < 0 ? 'eq' : key.slice(at + 2), value });
      } else if (!quoted && /^(and|or|not)$/i.test(key)) toks.push({ kind: key.toLowerCase() as 'and' });
      else toks.push({ kind: 'term', field: 'title', op: 'contains', value: key });
    }
  }
  return toks;
}

/** The fields that a query asks for. Null if the query is not valid. */
export function fieldsOf(query: string): string[] | null {
  try {
    return tokenize(query).flatMap((t) => (t.kind === 'term' ? [t.field] : []));
  } catch {
    return null;
  }
}

const not = (a: Answer): Answer => (a === null ? null : !a);

/** False if one is false, else null if one is null. */
const every = (tests: Test[]): Test =>
  tests.length === 1
    ? tests[0]
    : (doc) => {
        let answer: Answer = true;
        for (const test of tests) {
          const a = test(doc);
          if (a === false) return false;
          if (a === null) answer = null;
        }
        return answer;
      };

const some = (tests: Test[]): Test => {
  const none = every(tests.map((test) => (doc) => not(test(doc))));
  return tests.length === 1 ? tests[0] : (doc) => not(none(doc));
};

/** Lower case letter by letter, as PostgreSQL does it. `toLowerCase` of a whole text looks at the neighbours of a letter. */
export function lower(text: string): string {
  if (/^[\x00-\x7f]*$/.test(text)) return text.toLowerCase();
  return Array.from(text, (c) => String.fromCodePoint(c.toLowerCase().codePointAt(0)!)).join('');
}

function parseBool(v: string): boolean | null {
  v = v.toLowerCase();
  return ['true', 'yes', '1'].includes(v) ? true : ['false', 'no', '0'].includes(v) ? false : null;
}

const COMPARE: Record<string, (a: number, b: number) => boolean> = {
  eq: (a, b) => a === b,
  not: (a, b) => a !== b,
  gt: (a, b) => a > b,
  gte: (a, b) => a >= b,
  lt: (a, b) => a < b,
  lte: (a, b) => a <= b,
};

function parseNumber(v: string): number | null {
  if (/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(v)) return Number(v);
  const inf = /^([+-]?)inf(inity)?$/i.exec(v);
  return inf ? (inf[1] === '-' ? -Infinity : Infinity) : null;
}

/** A moment, or a period from the first time up to, but not including, the second. In milliseconds. */
type When = { at: number } | { from: number; to: number };

const DAY = 86_400_000;

/** The time in UTC, or null if there is no such day or time. */
function utc(y: number, mo: number, d: number, h = 0, mi = 0, s = 0): number | null {
  const date = new Date(0);
  date.setUTCFullYear(y, mo - 1, d);
  if (date.getUTCMonth() !== mo - 1 || date.getUTCDate() !== d || h > 23 || mi > 59 || s > 60) return null;
  return date.getTime() + ((h * 60 + mi) * 60 + s) * 1000;
}

function parseDate(text: string, now: number): When {
  let v = text.trim();
  const bad = new QueryError(`"${v}" is not a date. Use 2026-01-31, or an age such as 2w`);
  const age = /^([+-]?\d+)([dwmy])$/.exec(v);
  if (age) {
    const days = Number(age[1]) * { d: 1, w: 7, m: 30, y: 365 }[age[2] as 'd'];
    if (Math.abs(days) >= 1_000_000) throw bad;
    return { at: now - days * DAY };
  }
  const full = /^(\d{4})-(\d\d)-(\d\d)[Tt ](\d\d):(\d\d):(\d\d)(?:\.(\d+))?(?:[Zz]|([+-])(\d\d):(\d\d))$/.exec(v);
  if (full) {
    const at = utc(...(full.slice(1, 7).map(Number) as [number, number, number, number, number, number]));
    const offset = (Number(full[9] ?? 0) * 60 + Number(full[10] ?? 0)) * 60_000 * (full[8] === '-' ? -1 : 1);
    // PostgreSQL has microseconds.
    if (at !== null && Number(full[10] ?? 0) < 60 && Number(full[9] ?? 0) < 24) return { at: at - offset + Number((full[7] ?? '').slice(0, 6).padEnd(6, '0')) / 1000 };
  }
  const digits = '\\s*(\\d{1,2})';
  /** The time that starts with these numbers, if there is one. */
  const start = (pattern: string, text: string): [at: number, year: number, month: number] | null => {
    const m = new RegExp(`^(\\d{4})-${pattern}$`).exec(text)?.slice(1).map(Number);
    const at = m && utc(m[0], m[1], m[2], m[3], m[4], m[5]);
    return typeof at === 'number' ? [at, m![0], m![1]] : null;
  };
  const day = `${digits}-${digits}`;
  const time = `${day}T${digits}:${digits}:${digits}`;
  const found =
    v.length === 4 ? start(day, `${v}-01-01`)
    : v.length === 7 ? start(day, `${v}-01`)
    : v.length === 10 ? start(day, v)
    : start(time, v.replace(' ', 'T') + (v.length === 13 ? ':00:00' : v.length === 16 ? ':00' : ''));
  if (!found) throw bad;
  const [from, year, month] = found;
  const to =
    v.length === 4 ? utc(year + 1, 1, 1)!
    : v.length === 7 ? utc(month === 12 ? year + 1 : year, (month % 12) + 1, 1)!
    : from + (v.length === 10 ? DAY : v.length === 13 ? 3_600_000 : v.length === 16 ? 60_000 : 1000);
  return { from, to };
}

const time = (text: string | null) => (text === null ? null : Date.parse(text));

const TEXT: Record<string, (d: Doc) => string | null> = {
  title: (d) => d.title,
  author: (d) => d.author,
  site: (d) => d.site_name,
  url: (d) => d.url,
  note: (d) => d.note,
  excerpt: (d) => d.excerpt,
};
const TIMES: Record<string, (d: Doc) => string | null> = {
  saved: (d) => d.saved_at,
  updated: (d) => d.updated_at,
  opened: (d) => d.last_opened_at,
};
const CATEGORIES: Record<string, string> = { articles: 'article', pdfs: 'pdf', feed: 'rss' };

/** The same limits as on the server: the longest query in characters, and how deep parentheses and NOT can be inside each other. */
const LONGEST = 4000;
const DEEPEST = 64;

class Parser {
  private toks: Tok[];
  private now: number;
  private pos = 0;
  private depth = 0;
  needsServer = false;

  constructor(toks: Tok[], now: number) {
    this.toks = toks;
    this.now = now;
  }

  parse(): Test {
    if (!this.toks.length) throw new QueryError('the query is empty');
    const test = this.or();
    if (this.pos < this.toks.length) throw new QueryError('there is a ")" with no "("');
    return test;
  }

  private or(): Test {
    const parts = [this.and()];
    while (this.toks[this.pos]?.kind === 'or') {
      this.pos++;
      parts.push(this.and());
    }
    return some(parts);
  }

  private and(): Test {
    const parts = [this.unary()];
    for (;;) {
      const kind = this.toks[this.pos]?.kind;
      if (kind === 'and') this.pos++;
      else if (kind !== 'term' && kind !== '(' && kind !== 'not') return every(parts);
      parts.push(this.unary());
    }
  }

  /** Goes one level deeper for `inner`. */
  private nested(inner: () => Test): Test {
    if (this.depth === DEEPEST) throw new QueryError('The query is nested too deeply.');
    this.depth++;
    const test = inner();
    this.depth--;
    return test;
  }

  private unary(): Test {
    const tok = this.toks[this.pos];
    if (!tok) throw new QueryError('the query stops too early');
    if (tok.kind === ')') throw new QueryError('there is a ")" with no "("');
    this.pos++;
    if (tok.kind === 'not') {
      const test = this.nested(() => this.unary());
      return (doc) => not(test(doc));
    }
    if (tok.kind === '(') {
      const test = this.nested(() => this.or());
      if (this.toks[this.pos]?.kind !== ')') throw new QueryError('a parenthesis is not closed');
      this.pos++;
      return test;
    }
    if (tok.kind !== 'term') throw new QueryError('AND and OR must be between two terms');
    return this.term(tok.field, tok.op, tok.value);
  }

  /** For a term that is valid, but that the copy cannot answer. */
  private server(): Test {
    this.needsServer = true;
    return () => null;
  }

  private term(field: string, op: string, value: string): Test {
    const badOp = () => new QueryError(`"${field}" does not have the operator "__${op}"`);
    const bool = (message: string) => {
      const want = parseBool(value);
      if (want === null) throw new QueryError(message);
      return want;
    };
    const exact = (of: (d: Doc) => string, want: string): Test => {
      if (op === 'eq') return (d) => of(d) === want;
      if (op === 'not') return (d) => of(d) !== want;
      throw badOp();
    };
    if (Object.hasOwn(TEXT, field)) {
      const of = TEXT[field];
      const want = lower(value);
      if (op === 'eq' || op === 'contains') {
        return (d) => {
          const text = of(d);
          return text === null ? null : op === 'eq' ? lower(text) === want : lower(text).includes(want);
        };
      }
      if (op === 'not') return (d) => of(d) === null || lower(of(d)!) !== want;
      const exists = op === 'exists' ? parseBool(value) : null;
      if (exists === null) throw badOp();
      return (d) => !!of(d) === exists;
    }
    switch (field) {
      case 'domain': {
        const want = lower(value);
        if (op === 'eq' || op === 'contains') return (d) => (d.url === null ? null : lower(d.url).includes(want));
        if (op === 'not') return (d) => d.url === null || !lower(d.url).includes(want);
        throw badOp();
      }
      case 'type':
      case 'category': {
        const want = value.toLowerCase();
        return exact((d) => d.category, Object.hasOwn(CATEGORIES, want) ? CATEGORIES[want] : want);
      }
      case 'location': {
        const want = value.toLowerCase();
        if (!['inbox', 'later', 'shortlist', 'archive', 'feed'].includes(want)) throw new QueryError(`"${value}" is not a location`);
        return exact((d) => d.location, want);
      }
      case 'status': {
        const want = value.toLowerCase();
        if (!['processing', 'ready', 'failed'].includes(want)) throw new QueryError(`"${value}" is not a status. Use processing, ready or failed`);
        return exact((d) => d.status, want);
      }
      case 'feed':
      case 'shared':
      case 'seen': {
        const want = bool(`"${field}" must be true or false`);
        if (op !== 'eq' && op !== 'not') throw badOp();
        const is = op === 'eq' ? want : !want;
        return (d) => (field === 'feed' ? d.location === 'feed' : field === 'shared' ? !!d.shared_at : d.seen) === is;
      }
      case 'tag': {
        const want = value.toLowerCase();
        if (op === 'eq') return (d) => d.tags.includes(want);
        if (op === 'not') return (d) => !d.tags.includes(want);
        if (op === 'contains') return (d) => d.tags.some((t) => t.includes(want));
        if (op !== 'exists') throw badOp();
        const exists = bool('"tag__exists" must be true or false');
        return (d) => d.tags.length > 0 === exists;
      }
      // These are never "unknown": a document without a kind is not of the kind `news`, so `NOT kind:news` matches it.
      case 'topic': {
        const of = (d: Doc) => d.topics ?? [];
        const want = value.toLowerCase();
        // A topic has the documents of the topics inside it too.
        const has = (d: Doc) => of(d).some((t) => t === want || t.startsWith(`${want}/`));
        if (op === 'eq') return has;
        if (op === 'not') return (d) => !has(d);
        if (op !== 'exists') throw badOp();
        const exists = bool('"topic__exists" must be true or false');
        return (d) => of(d).length > 0 === exists;
      }
      case 'kind':
      case 'language':
      case 'problem': {
        const of = (d: Doc) => d[field] ?? null;
        const want = value.toLowerCase();
        if (op === 'exists' || (field === 'problem' && want === 'any' && (op === 'eq' || op === 'not'))) {
          const exists = op === 'exists' ? bool(`"${field}__exists" must be true or false`) : op === 'eq';
          return (d) => (of(d) !== null) === exists;
        }
        if (field === 'kind' && !KINDS.includes(want)) throw new QueryError(`"${value}" is not a kind. Use one of: ${KINDS.join(', ')}`);
        if (field === 'problem' && !PROBLEMS.includes(want)) throw new QueryError(`"${value}" is not a problem. Use any, or one of: ${PROBLEMS.join(', ')}`);
        if (field === 'language' && !/^[a-z]{2}$/.test(want)) throw new QueryError(`"${value}" is not a language. Use two letters, such as en`);
        if (op !== 'eq' && op !== 'not') throw badOp();
        return (d) => (of(d) === want) === (op === 'eq');
      }
      case 'organized':
        bool('"organized" must be true or false');
        if (op !== 'eq' && op !== 'not') throw badOp();
        // Only the job asks for this, so a sync does not have it.
        return this.server();
      case 'organize_version':
        if (parseNumber(value.replace(/%+$/, '')) === null) throw new QueryError(`"${value}" is not a number`);
        if (!Object.hasOwn(COMPARE, op)) throw badOp();
        return this.server();
      case 'words':
      case 'highlights':
      case 'progress':
      case 'furthest': {
        let want = parseNumber(value.replace(/%+$/, ''));
        if (want === null) throw new QueryError(`"${value}" is not a number`);
        // Progress is stored as 0 to 1. A query can give it as a percentage.
        if ((field === 'progress' || field === 'furthest') && (want > 1 || value.endsWith('%'))) want /= 100;
        if (!Object.hasOwn(COMPARE, op)) throw badOp();
        const [compare, n] = [COMPARE[op], want];
        const of = { words: (d: Doc) => d.word_count, highlights: (d: Doc) => d.highlight_count, progress: (d: Doc) => d.reading_progress, furthest: furthestOf }[field];
        return (d) => compare(of(d), n);
      }
      case 'saved':
      case 'updated':
      case 'published':
      case 'opened': {
        if (op === 'exists') {
          const exists = bool('"__exists" must be true or false');
          const of = field === 'published' ? (d: Doc) => d.published_at : TIMES[field];
          return (d) => (of(d) !== null) === exists;
        }
        if (!Object.hasOwn(COMPARE, op)) throw badOp();
        const when = parseDate(value, this.now);
        // The copy has the publication date in the words of the page, not as a time.
        if (field === 'published') return this.server();
        // `saved:2026-01` is any time in that month. A comparison is with the start of the period.
        const test: (t: number) => boolean =
          'at' in when ? (t) => COMPARE[op](t, when.at)
          : op === 'eq' ? (t) => t >= when.from && t < when.to
          : op === 'not' ? (t) => t < when.from || t >= when.to
          : op === 'gt' || op === 'gte' ? (t) => t >= when.from
          : (t) => t < when.from;
        return (d) => {
          const t = time(TIMES[field](d));
          return t === null ? null : test(t);
        };
      }
      case 'import': {
        if (op === 'exists') bool('"import__exists" must be true or false');
        else if (op !== 'eq' && op !== 'not') throw badOp();
        else if (!/^[+-]?\d+$/.test(value) || BigInt.asIntN(64, BigInt(value.replace('+', ''))) !== BigInt(value.replace('+', ''))) {
          throw new QueryError(`"${value}" is not the number of an import`);
        }
        return this.server();
      }
      default:
        throw new QueryError(`"${field}" is not a field`);
    }
  }
}

/** Says which documents match a query. Throws `QueryError`, or `NeedsServer` if the copy on the device cannot tell. `longest` is only for a test. */
export function compileFilter(query: string, now = Date.now(), longest = LONGEST): (doc: Doc) => boolean {
  if ([...query].length > longest) throw new QueryError(`The query is too long. It can have at most ${longest} characters.`);
  const parser = new Parser(tokenize(query), now);
  const test = parser.parse();
  if (parser.needsServer) throw new NeedsServer();
  return (doc) => test(doc) === true;
}
