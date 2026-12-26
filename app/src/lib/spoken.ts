import { firstIndex, rangeOf, registry, type Match, type Piece } from './find';
import { guessLanguage } from './language';
import { PAUSE, Splitter, type Utterance } from './speech';

/**
 * Reads an article for the voice, and marks the spoken sentence. Like the find, it never changes the nodes: the mark is a range,
 * and the CSS Custom Highlight API draws it (`::highlight(speech)` in `app.css`). A browser without the API shows no mark.
 */
export interface Spoken {
  list: Utterance[];
  pieces: Piece[];
}

/** Code and tables make no sense without their layout. The text in a player is for browsers that cannot play it. */
const SKIPPED = new Set(['PRE', 'TABLE', 'VIDEO', 'AUDIO', 'SVG', 'MATH', 'SCRIPT', 'STYLE']);

/** How to say a word in Chinese or Japanese, above it, and the brackets around that. The voice reads the word itself. */
const RUBY = new Set(['RT', 'RP', 'RTC']);

/** The number of a footnote after a word. */
const isFootnote = (el: HTMLElement) => el.tagName === 'SUP' && /^\s*(\[?\d{1,3}\]?|[*†‡§])\s*$/.test(el.textContent ?? '') && !!(el.closest('a') ?? el.querySelector('a'));

export function readAloud(root: HTMLElement): Spoken {
  const text = new Splitter();
  const pieces: Piece[] = [];
  let at = 0;
  const visit = (parent: Element, visible: boolean, lang: string | null) => {
    // Only the summary of closed details can be seen.
    const closed = parent.tagName === 'DETAILS' && !(parent as HTMLDetailsElement).open;
    const summary = closed ? parent.querySelector(':scope > summary') : null;
    for (const node of parent.childNodes) {
      if (node.nodeType !== Node.TEXT_NODE && node.nodeType !== Node.ELEMENT_NODE) continue;
      const hidden = closed && node !== summary;
      if (node.nodeType === Node.TEXT_NODE) {
        const { data } = node as Text;
        if (visible && data && !hidden) {
          pieces.push({ node: node as Text, start: at });
          text.text(data, at, lang);
        }
        at += data.length;
        continue;
      }
      const el = node as HTMLElement;
      const tag = el.tagName.toUpperCase();
      if (tag === 'BR' && !hidden) text.line(at);
      const style = hidden || RUBY.has(tag) || isFootnote(el) ? null : getComputedStyle(el);
      if (!style || style.display === 'none') {
        at += el.textContent?.length ?? 0;
        continue;
      }
      const inline = /^(inline|contents|ruby)/.test(style.display);
      const pause = /^H[1-6]$/.test(tag) ? PAUSE.heading : /^(LI|DT|DD)$/.test(tag) ? PAUSE.item : PAUSE.block;
      if (!inline) text.stop(PAUSE.block);
      if (SKIPPED.has(tag)) at += el.textContent?.length ?? 0;
      else visit(el, style.visibility === 'visible', el.getAttribute('lang')?.trim() || lang);
      if (!inline) text.stop(pause);
    }
  };
  visit(root, true, null);
  const list = text.done();
  // Most pages lose their language on the way here.
  const unknown = list.filter((u) => u.lang === null);
  const lang = guessLanguage(textOf(unknown));
  for (const u of unknown) u.lang = lang;
  return { list, pieces };
}

/** Enough of the text to guess its language. */
function textOf(list: readonly Utterance[]): string {
  let text = '';
  for (const u of list) if ((text += `${u.text} `).length > 20_000) break;
  return text;
}

export const spokenRange = (spoken: Spoken, match: Match) => rangeOf(spoken.pieces, match);

/** The first sentence for which this is true, or the number of sentences. It must stay true after that. */
export const firstSentence = (spoken: Spoken, isTrue: (range: Range) => boolean) =>
  firstIndex(spoken.list.length, (i) => {
    const range = spokenRange(spoken, spoken.list[i]);
    return !!range && isTrue(range);
  });

export function markSpoken(range: Range | null) {
  const marks = registry();
  if (!marks) return;
  if (!range) return void marks.delete('speech');
  const mark = new Highlight(range);
  // The matches of the find are over it.
  mark.priority = -1;
  marks.set('speech', mark);
}
