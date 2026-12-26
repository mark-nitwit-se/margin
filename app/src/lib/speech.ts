/**
 * What is read aloud: the sentences of an article, where the view follows them, and which voice says them. Without a browser:
 * `spoken.ts` reads the article, and `player.svelte.ts` speaks.
 */

/**
 * The longest text that the voice gets at once, in characters. Chrome falls silent after about 15 seconds of one text with some
 * voices, and a pause starts the text again. At half the speed, the voice needs about 15 seconds for half of this.
 */
export const LONGEST = 110;
/** A character of a script without spaces, or a syllable of Korean, takes as long as this many letters. So there are 60 of them. */
const DENSE = LONGEST / 60;

/** The pause after a block, in milliseconds. Between two sentences the voice makes its own. */
export const PAUSE = { heading: 600, item: 350, block: 250 };

/** One sentence, or a part of a long one. */
export interface Utterance {
  /** What the voice says: the text of the article with single spaces. */
  text: string;
  /** Where it is in the text content of the article, like the offsets of a highlight. */
  start: number;
  end: number;
  /** The `lang` of the element that has most of it, or null. */
  lang: string | null;
  /** How long to wait after it, in milliseconds. */
  pause: number;
  /** Where each character of its block comes from, and where in there the sentence begins. */
  at: readonly number[];
  from: number;
}

/** Where a character of the spoken text is in the article. The voice says which word it is at. */
export const offsetOf = (u: Utterance, char: number) => u.at[u.from + Math.max(0, Math.min(char, u.text.length - 1))];

/** The first sentence that ends after this offset, or the number of sentences. */
export function sentenceAt(list: readonly Utterance[], offset: number): number {
  let low = 0;
  let high = list.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (list[middle].end > offset) high = middle;
    else low = middle + 1;
  }
  return low;
}

// ---------------------------------------------------------------- sentences

const ENDS = '.!?…。！？｡．؟۔।॥';
/** They end a sentence without a space after them. */
const WIDE = '。！？｡．';
/** What can come between the end of a sentence and the space after it: quotes, brackets, and the number of a footnote. */
const CLOSERS = /(?:["'”’»›)\]}」』】）]|\[\d{1,3}\]| [»›])*/y;
const OPENERS = /["'“‘„«‹([{¿¡—–\- ]*/y;
const INITIALS = /^(?:\p{L}\.)*\p{L}$/u;
/** A name comes after these, so its capital says nothing. */
const TITLES = new Set('dr mr mrs ms mx prof st sr jr rev gen col sgt capt lt cmdr hon gov sen rep pres mme mlle hr fr vs cf ca eg ie bzw dvs resp approx'.split(' '));
/** They are abbreviations when a number comes after them. */
const BEFORE_NUMBER = new Set('no nos nr nrs fig figs p pp s vol vols ch chap sec sect art eq ed al kap abs jan feb mar apr jun jul aug sep sept oct okt nov dec dez'.split(' '));

const isDigit = (c: string) => c >= '0' && c <= '9';

/** If the sentence that begins at `from` ends with the sign at `i`. Gives where the next one begins to be possible, or -1. */
function endAt(text: string, from: number, i: number): number {
  let to = i + 1;
  while (to < text.length && ENDS.includes(text[to])) to++;
  CLOSERS.lastIndex = to;
  const after = to + (CLOSERS.exec(text)?.[0].length ?? 0);
  if (after >= text.length) return text.length;
  if (WIDE.includes(text[to - 1])) return after;
  // A number such as 3.5, an address, or initials without spaces.
  if (text[after] !== ' ') return -1;
  OPENERS.lastIndex = after;
  const next = String.fromCodePoint(text.codePointAt(after + (OPENERS.exec(text)?.[0].length ?? 0)) ?? 32);
  // It goes on: "e.g. this", "Stop!" they said, a pause with dots.
  if (next === next.toLowerCase() && next !== next.toUpperCase()) return -1;
  if (to - i > 1 || text[i] !== '.') return after;
  const begin = Math.max(from, text.lastIndexOf(' ', i) + 1);
  const word = text.slice(begin, i).replace(/^["'“‘„«‹([{¿¡—–-]+/, '');
  if (INITIALS.test(word) || TITLES.has(word.toLowerCase())) return -1;
  if (isDigit(next) && BEFORE_NUMBER.has(word.toLowerCase())) return -1;
  // The number of a list item.
  if (begin === from && /^\d{1,3}$/.test(word)) return -1;
  return after;
}

/** Scripts that write words without a space between them. */
const NO_SPACES = /[\u0e00-\u0fff\u1000-\u109f\u1780-\u17ff\u3040-\u30ff\u3400-\u9fff\ud840-\ud87f\uf900-\ufaff]/;
const HANGUL = /[\uac00-\ud7af]/;
const COMMA = /[,;:，、；：،؛]["'”’»)\]]*(?= )|[，、；：]| [—–-](?= )/g;

/**
 * Where to divide a text that is too long: after a comma, or else at a space. Never inside a word, however long that is. A slow voice
 * gets less at once. `Speaker` asks for that, because the speed can change at any time.
 */
export function divide(text: string, from: number, to: number, rate = 1): number {
  const cost = (i: number) => (NO_SPACES.test(text[i]) || HANGUL.test(text[i]) ? DENSE : 1);
  const longest = LONGEST * Math.min(1, rate) + 1e-9;
  let all = 0;
  for (let i = from; i < to && all <= 2 * longest; i++) all += cost(i);
  if (all <= longest) return to;
  // What is only a little too long gets two halves, and not one word alone at the end.
  let room = Math.min(longest, all * 0.6);
  let most = from;
  while ((room -= cost(most)) >= 0) most++;
  const part = text.slice(from, most + 1);
  let comma = 0;
  for (const m of part.matchAll(COMMA)) if (m.index + m[0].length <= most - from) comma = m.index + m[0].length;
  if (comma >= (most - from) * 0.4) return from + comma;
  const space = part.lastIndexOf(' ');
  if (space > 0) return from + space;
  if (NO_SPACES.test(part)) {
    const low = text.charCodeAt(most);
    return most - (low >= 0xdc00 && low <= 0xdfff ? 1 : 0);
  }
  const next = text.indexOf(' ', most);
  return next < 0 || next > to ? to : next;
}

/** An address that can be seen. The end of a sentence after it does not belong to it, and Chinese and Japanese go on without a space. */
const ADDRESS = /(?:\bhttps?:\/\/|\bwww\.)[^\s\u3000-\u30ff\u3400-\u9fff\uff00-\uffef]+|\b(?:[a-z\d-]+\.)+[a-z]{2,}\/[^\s\u3000-\u30ff\u3400-\u9fff\uff00-\uffef]*/gi;
const AFTER_ADDRESS = /[.,;:!?…)\]}>'"’”»]+$/;
const HOST = /^(?:https?:\/\/)?(?:[^/?#@]*@)?(?:www\.)?([^/?#:]+)/i;
/** A word longer than this is none: a key, or code. */
const LONG_WORD = /\S{81,}/g;

/** The parts of a block that the voice leaves out: all of an address but its host, and words that nobody can say. */
function leftOut(text: string): { from: number; to: number }[] {
  const parts: { from: number; to: number }[] = [];
  const hosts = text.replace(ADDRESS, (found, at: number) => {
    const address = found.replace(AFTER_ADDRESS, '');
    const host = HOST.exec(address);
    if (!host || !host[1].includes('.')) return found;
    const begin = at + host[0].length - host[1].length;
    parts.push({ from: at, to: begin }, { from: at + host[0].length, to: at + address.length });
    // The rest of an address is no long word any more.
    return ' '.repeat(address.length) + found.slice(address.length);
  });
  for (const m of hosts.matchAll(LONG_WORD)) if (!NO_SPACES.test(m[0])) parts.push({ from: m.index, to: m.index + m[0].length });
  return parts.filter((p) => p.to > p.from).sort((a, b) => a.from - b.from);
}

/** What nobody hears, such as a soft hyphen. A voice can stop at it, in the middle of a word. */
const SILENT = '\u00ad\u200b\u2060\ufeff';

/** Reads the text of an article, block by block, and divides it into sentences. `done` gives them. */
export class Splitter {
  private list: Utterance[] = [];
  private chars: string[] = [];
  private at: number[] = [];
  /** Which language begins where in the block. */
  private langs: { from: number; lang: string | null }[] = [];
  private breaks = 0;

  /** Adds text that starts at `at` in the article. */
  text(source: string, at: number, lang: string | null) {
    if (this.langs.at(-1)?.lang !== lang || !this.langs.length) this.langs.push({ from: this.chars.length, lang });
    for (let i = 0; i < source.length; i++) {
      const char = source[i];
      // First, because one of them (U+FEFF) is white space for a regular expression.
      if (SILENT.includes(char)) continue;
      if (/\s/.test(char)) this.space(at + i);
      else {
        this.chars.push(char);
        this.at.push(at + i);
        this.breaks = 0;
      }
    }
  }

  private space(at: number) {
    if (!this.chars.length || this.chars.at(-1) === ' ') return;
    this.chars.push(' ');
    this.at.push(at);
  }

  /** A line break. Two of them end a paragraph. */
  line(at: number) {
    this.space(at);
    if (++this.breaks > 1) this.stop(PAUSE.block);
  }

  /** The end of a block, with the pause after it. */
  stop(pause: number) {
    this.breaks = 0;
    this.leaveOut();
    const { chars, at, langs } = this;
    if (chars.at(-1) === ' ') chars.pop();
    if (chars.length) this.divide(chars.join(''), at, langs);
    this.chars = [];
    this.at = [];
    this.langs = [];
    const last = this.list.at(-1);
    if (last) last.pause = Math.max(last.pause, pause);
  }

  /** Takes what the voice leaves out from the block. Each character that stays keeps its place in the article. */
  private leaveOut() {
    const parts = leftOut(this.chars.join(''));
    if (!parts.length) return;
    const { chars, at, langs } = this;
    [this.chars, this.at, this.langs] = [[], [], []];
    let [part, lang] = [0, 0];
    for (let i = 0; i <= chars.length; i++) {
      while (langs[lang]?.from === i) this.langs.push({ from: this.chars.length, lang: langs[lang++].lang });
      while (parts[part]?.to <= i) part++;
      if (i === chars.length || parts[part]?.from <= i) continue;
      if (chars[i] === ' ') this.space(at[i]);
      else {
        this.chars.push(chars[i]);
        this.at.push(at[i]);
      }
    }
  }

  private divide(text: string, at: number[], langs: { from: number; lang: string | null }[]) {
    const add = (from: number, to: number) => {
      while (from < to) {
        const cut = divide(text, from, to);
        this.add(text, from, cut, at, langs);
        from = text[cut] === ' ' ? cut + 1 : cut;
      }
    };
    let from = 0;
    for (let i = 0; i < text.length; i++) {
      if (!ENDS.includes(text[i])) continue;
      const end = endAt(text, from, i);
      if (end < 0) {
        while (ENDS.includes(text[i + 1] ?? ' ')) i++;
        continue;
      }
      add(from, end);
      from = text[end] === ' ' ? end + 1 : end;
      i = from - 1;
    }
    add(from, text.length);
  }

  private add(text: string, from: number, to: number, at: number[], langs: { from: number; lang: string | null }[]) {
    const said = text.slice(from, to);
    // A row of stars or a dash. A voice would read the name of the sign, or nothing.
    if (!/[\p{L}\p{N}]/u.test(said)) return;
    let [lang, most] = [null as string | null, 0];
    if (langs.length < 2) lang = langs[0]?.lang ?? null;
    else {
      const sizes = new Map<string | null, number>();
      langs.forEach((l, i) => {
        const size = Math.min(to, langs[i + 1]?.from ?? to) - Math.max(from, l.from);
        if (size > 0) sizes.set(l.lang, (sizes.get(l.lang) ?? 0) + size);
      });
      for (const [l, size] of sizes) if (size > most) [lang, most] = [l, size];
    }
    this.list.push({ text: said, start: at[from], end: at[to - 1] + 1, lang, pause: 0, at, from });
  }

  done(): Utterance[] {
    this.stop(0);
    return this.list;
  }
}

// ---------------------------------------------------------------- the view

/**
 * Where the text has to scroll so that the spoken sentence is in view, or null if it can stay. The sentence stays in the upper part,
 * so that the user sees what comes next. `top` and `bottom` are its pixels from the top of the view, and `scroll` is where the view is.
 */
export function followTop(box: { top: number; bottom: number }, height: number, scroll: number): number | null {
  const fits = box.bottom - box.top < height * 0.6;
  if (box.top >= 0 && (box.bottom <= height * 0.7 || (!fits && box.top <= height * 0.3))) return null;
  return Math.max(0, scroll + box.top - height * (fits ? 0.25 : 0.08));
}

// ---------------------------------------------------------------- the start

/** While the voice speaks, its key starts at a new paragraph only this long after the user went there. Then it is a pause again. */
const PICKED = 8000;

/**
 * If the voice starts at the paragraph that the user went to with the arrow keys, and not where it was. `pickedAt` is when that was,
 * and `turnedAt` when the voice last started or stopped: a paragraph from before says nothing about now.
 */
export const startsAtPicked = (pickedAt: number, turnedAt: number, playing: boolean, now: number) => pickedAt > turnedAt && (!playing || now - pickedAt < PICKED);

// ---------------------------------------------------------------- the speed

export const RATES = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2, 2.5, 3];
/** What the button goes through. */
const ROUND = [1, 1.25, 1.5, 2, 0.75];

/** The speed in the settings. It can be missing or damaged. */
export const readRate = (value: unknown): number => (typeof value === 'number' && value >= RATES[0] && value <= RATES.at(-1)! ? value : 1);

export const faster = (rate: number) => RATES.find((r) => r > rate) ?? RATES.at(-1)!;
export const slower = (rate: number) => RATES.filter((r) => r < rate).at(-1) ?? RATES[0];
export function nextRate(rate: number): number {
  const i = ROUND.indexOf(rate);
  return i >= 0 ? ROUND[(i + 1) % ROUND.length] : rate > 1 && rate < 2 ? 2 : 1;
}

// ---------------------------------------------------------------- the voices

/** What is needed of a `SpeechSynthesisVoice`. */
export interface Voice {
  name: string;
  lang: string;
  voiceURI: string;
  /** False: the browser sends the text to a server. */
  localService: boolean;
  default: boolean;
}

/** The voices that the user chose on this device, by language. `''` is for text whose language is not known. */
export type Chosen = Readonly<Record<string, ChosenVoice>>;
/** Two voices can have the same `voiceURI`. */
export type ChosenVoice = Pick<Voice, 'voiceURI' | 'name' | 'lang'>;
export const isSameVoice = (a: ChosenVoice, b: ChosenVoice) => a.voiceURI === b.voiceURI && a.name === b.name && a.lang === b.lang;

/** `en` for `en-US` and `en_US`, and `''` for nothing. */
export const baseOf = (lang: string | null | undefined) => (lang ?? '').trim().toLowerCase().split(/[-_]/)[0];

/** Voices for fun, and those of a time when they were worse. macOS has them first in the alphabet. */
const ODD =
  /^(albert|bad news|bahh|bells|boing|bubbles|cellos|good news|jester|organ|superstar|trinoids|whisper|wobble|zarvox|fred|junior|kathy|ralph|deranged|hysterical|pipe organ|eddy|flo|grandma|grandpa|reed|rocko|sandy|shelley)\b/i;

const allowed = <V extends Voice>(voices: readonly V[], online: boolean) => (online ? [...voices] : voices.filter((v) => v.localService));

/**
 * The voice for a text in this language: the one that the user chose, or else the best one of the language. Without a language, or
 * without a voice for it, that is the voice of the device, or else the best one of the languages of the user (`languages`, the first
 * one first). Null if there is none.
 */
export function voiceFor<V extends Voice>(voices: readonly V[], lang: string | null, chosen: Chosen, online: boolean, languages: readonly string[]): V | null {
  const list = allowed(voices, online);
  const base = baseOf(lang);
  const wish = Object.hasOwn(chosen, base) ? chosen[base] : null;
  const kept = wish && (list.find((v) => isSameVoice(v, wish)) ?? list.find((v) => v.voiceURI === wish.voiceURI));
  if (kept) return kept;
  // Safari says of every voice that it is the default, and Firefox can say it of several. That means nothing.
  const defaults = voices.filter((v) => v.default);
  const device = defaults.length === 1 ? defaults[0] : null;
  const best = (of: V[], wanted: readonly string[]): V | null => {
    const same = (a: string, b: string) => a.toLowerCase().replace('_', '-') === b.toLowerCase().replace('_', '-');
    const score = (v: V) => {
      const place = wanted.findIndex((w) => same(w, v.lang));
      return (ODD.test(v.name) ? 0 : 1000) + (v === device ? 500 : 0) + (v.localService ? 200 : 0) + (place < 0 ? 0 : 100 - Math.min(place, 90)) + (/premium|enhanced/i.test(v.name) ? 5 : 0);
    };
    return of.reduce<V | null>((a, b) => (a && score(a) >= score(b) ? a : b), null);
  };
  const ofLang = (l: string) => list.filter((v) => baseOf(v.lang) === l);
  if (base) {
    const own = best(ofLang(base), [lang!, ...languages]);
    if (own) return own;
  }
  if (device && list.includes(device)) return device;
  for (const l of languages) {
    const own = best(ofLang(baseOf(l)), languages);
    if (own) return own;
  }
  return best(list.filter((v) => v.default), languages) ?? best(list, languages);
}

/** The voices for the menu, by language: that of the text first, then those of the user, then the others by name. */
export function voiceGroups<V extends Voice>(voices: readonly V[], lang: string | null, online: boolean, languages: readonly string[], nameOf: (lang: string) => string): { name: string; voices: V[] }[] {
  const groups = new Map<string, V[]>();
  for (const v of allowed(voices, online)) {
    const base = baseOf(v.lang);
    groups.set(base, [...(groups.get(base) ?? []), v]);
  }
  const first = [...new Set([baseOf(lang), ...languages.map(baseOf)])].filter((l) => groups.has(l));
  const rest = [...groups.keys()].filter((l) => !first.includes(l)).map((l) => ({ l, name: nameOf(l) }));
  rest.sort((a, b) => a.name.localeCompare(b.name));
  return [...first.map((l) => ({ l, name: nameOf(l) })), ...rest].map(({ l, name }) => ({
    name,
    voices: groups.get(l)!.sort((a, b) => Number(ODD.test(a.name)) - Number(ODD.test(b.name)) || a.name.localeCompare(b.name)),
  }));
}

/** The voices that were chosen on this device, from its storage. */
export function readChosen(stored: string | null): Record<string, ChosenVoice> {
  try {
    const value: unknown = JSON.parse(stored ?? '{}');
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
    const isVoice = (v: unknown) => !!v && typeof v === 'object' && ['voiceURI', 'name', 'lang'].every((key) => typeof (v as Record<string, unknown>)[key] === 'string');
    return Object.fromEntries(Object.entries(value).filter(([, v]) => isVoice(v))) as Record<string, ChosenVoice>;
  } catch {
    return {};
  }
}
