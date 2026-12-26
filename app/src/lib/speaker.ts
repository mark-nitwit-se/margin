/**
 * Says one sentence after the other, and gets on when the browser does not: the speech of browsers loses events, falls silent, and
 * drops what comes right after a `cancel`. There is nothing of a browser here, so that `node --test` can run it.
 *
 * The browser has one sentence at a time. A pause is a `cancel`, and the sentence begins again after it: `pause` of the browser
 * stops for good on Android, and in Chrome after a while.
 */

import { divide } from './speech.ts';

/** What the browser can do. */
export interface Voicebox<U, V> {
  /** The voice for a sentence, or null if there is none. */
  voice(u: U): V | null;
  /** The list of voices is still empty. Some browsers have it only after a moment. */
  noVoices(): boolean;
  speak(text: string, voice: V, rate: number, on: Events): void;
  cancel(): void;
  /** The browser says that it speaks. */
  speaking(): boolean;
}

export interface Events {
  start(): void;
  /** The voice is at this character of the text. Not all voices say it. `name` is that of the browser: `word` or `sentence`. */
  word(char: number, name?: string): void;
  end(): void;
  /** The `error` of the browser. */
  error(kind: string): void;
}

export interface Clock {
  now(): number;
  after(ms: number, run: () => void): unknown;
  drop(timer: unknown): void;
  /** Nobody sees the page. The browser can hold up its timers for a minute then. */
  hidden(): boolean;
}

export type State = 'idle' | 'playing' | 'paused';
/** `voice`: there is none. `silent`: it does not speak. `blocked`: the browser wants a click first. `network`: the voice needs a connection. */
export type Fault = 'voice' | 'silent' | 'blocked' | 'network';

export interface Listener {
  state(state: State): void;
  /** This sentence is the current one now. `jumped`: the user started or went there, and it does not follow what was heard before. */
  sentence(index: number, jumped: boolean): void;
  word(index: number, char: number): void;
  /** This sentence was spoken to its end, and took this many milliseconds. */
  heard(index: number, ms: number): void;
  /** The last sentence was spoken. */
  ended(): void;
  /** It paused because of this. */
  fault(fault: Fault): void;
}

/** What is spoken right after a `cancel` gets lost in some browsers. */
const AFTER_CANCEL = 60;
/** How long the list of voices can take. */
const VOICES = 3000;
const LOOK_FOR_VOICES = 100;
/** How often it looks if the voice still speaks. */
const LOOK = 500;
/** A voice that did not start by then never will. */
const START = 4000;
/** No voice is faster than this, in milliseconds for a letter. What ends earlier was not spoken. */
const FASTEST = 20;
/** Not even one letter is spoken in less. */
const SHORTEST = 80;
/**
 * A quick voice, in milliseconds for a character: the usual ones take 60 to 70. A voice that was quiet before that was cut off. Up to
 * `LOOK` goes by before this is seen, which is the tolerance for one that is quicker still.
 */
const QUICK = 45;
/** Two times that differ by less than this are the same, because each is seen up to `LOOK` too late. */
const SAME_TIME = 2 * LOOK;
/** No voice is slower than this, in milliseconds for a character. A digit or a sign can be a long word. */
const SLOWEST = { letter: 130, syllable: 350, sign: 500 };
const SYLLABLE = /[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/;
const SIGN = /[\p{N}\p{S}%&@#/]/u;
/** Some voices take no higher speed than this, and say nothing of it. */
const TOP_RATE = 2;

/** How long the slowest voice needs for a text. */
function slowest(text: string, rate: number): number {
  let ms = 0;
  for (const char of text) ms += SYLLABLE.test(char) ? SLOWEST.syllable : SIGN.test(char) ? SLOWEST.sign : SLOWEST.letter;
  return ms / Math.min(rate, TOP_RATE);
}

/** How long even the quickest voice needs for a text. Signs can be silent. */
const shortest = (text: string, rate: number) => Math.max(SHORTEST, ((text.match(/[\p{L}\p{N}]/gu)?.length ?? 0) * FASTEST) / rate);

/** So many sentences in a row that were not spoken mean that the voice does not work. */
const DUDS = 3;

export class Speaker<U extends { text: string; pause: number }, V> {
  state: State = 'idle';
  index = 0;
  private list: readonly U[] = [];
  private rate = 1;
  /** Events of an earlier turn come late, and mean nothing. */
  private turn = 0;
  private timer: unknown = null;
  /** The browser has a sentence. */
  private out = false;
  private cancelled = -Infinity;
  private askedAt = 0;
  private begunAt: number | null = null;
  /** The last sign of the voice, and the character where it was. */
  private signAt = 0;
  private char = 0;
  /** Since when the browser says that it does not speak, though nobody said the end. */
  private quietAt: number | null = null;
  /** How long the voice spoke the last time when it was quiet too early. */
  private lasted: number | null = null;
  /** The part of the sentence that the browser has. A slow voice gets a long sentence in several. */
  private from = 0;
  private until = 0;
  /** How long the parts before took. */
  private took = 0;
  /** How often this sentence went wrong. */
  private tries = 0;
  /** The sentences in a row that were left out, and where that began. */
  private duds = 0;
  private firstDud = 0;
  private playedAt = 0;

  private box: Voicebox<U, V>;
  private clock: Clock;
  private to: Listener;

  constructor(box: Voicebox<U, V>, clock: Clock, to: Listener) {
    this.box = box;
    this.clock = clock;
    this.to = to;
  }

  play(list: readonly U[], index: number) {
    if (!list[index]) return;
    this.silence();
    this.list = list;
    this.index = index;
    this.begin(true);
  }

  resume() {
    if (this.state === 'paused' && this.list[this.index]) this.begin(false);
  }

  private begin(jumped: boolean) {
    this.duds = 0;
    this.fresh();
    this.playedAt = this.clock.now();
    this.set('playing');
    const turn = this.turn;
    this.to.sentence(this.index, jumped);
    if (turn === this.turn && this.state === 'playing') this.say();
  }

  /** The sentence begins at its beginning. */
  private fresh() {
    this.from = this.took = this.tries = 0;
    this.lasted = null;
  }

  pause() {
    if (this.state !== 'playing') return;
    this.silence();
    this.set('paused');
  }

  stop() {
    this.silence();
    this.list = [];
    this.set('idle');
  }

  /** Goes to the next sentence (1) or the one before (-1). */
  step(by: 1 | -1) {
    if (this.state === 'idle' || !this.list[this.index + by]) return;
    this.silence();
    this.index += by;
    if (this.state === 'playing') this.begin(true);
    else this.to.sentence(this.index, true);
  }

  setRate(rate: number) {
    if (rate === this.rate) return;
    this.rate = rate;
    this.renew();
  }

  /** The voice or the speed is another one. The current sentence begins again with it. */
  renew() {
    if (this.state !== 'playing' || !this.out) return;
    this.fresh();
    this.silence();
    this.say();
  }

  /** The sentences are new ones, but the current one is still there, with this number. The voice goes on. */
  take(list: readonly U[], index: number) {
    if (this.state === 'idle') return;
    this.list = list;
    this.index = index;
  }

  private set(state: State) {
    if (state === this.state) return;
    this.state = state;
    this.to.state(state);
  }

  /** Nothing that was asked for until now counts any more. */
  private silence() {
    this.turn++;
    this.clock.drop(this.timer);
    this.timer = null;
    if (!this.out) return;
    this.out = false;
    this.cancelled = this.clock.now();
    this.box.cancel();
  }

  private later(ms: number, run: () => void) {
    this.clock.drop(this.timer);
    const { turn } = this;
    this.timer = this.clock.after(ms, () => turn === this.turn && run());
  }

  /** At once if it can be: Safari speaks for the first time only while it handles a click or a key. */
  private say(pause = 0) {
    const wait = Math.max(pause, this.cancelled + AFTER_CANCEL - this.clock.now());
    if (wait > 0) this.later(wait, () => this.speak());
    else this.speak();
  }

  private speak() {
    const u = this.list[this.index];
    const now = this.clock.now();
    const voice = this.box.voice(u);
    if (voice === null) {
      if (this.box.noVoices() && now - this.playedAt < VOICES) return this.later(LOOK_FOR_VOICES, () => this.speak());
      return this.giveUp('voice');
    }
    const text = u.text.slice(this.from, (this.until = divide(u.text, this.from, u.text.length, this.rate)));
    const turn = ++this.turn;
    const mine = (run: () => void) => () => void (turn === this.turn && run());
    this.out = true;
    this.askedAt = this.signAt = now;
    this.begunAt = null;
    this.char = 0;
    this.quietAt = null;
    this.later(LOOK, () => this.look());
    this.box.speak(text, voice, this.rate, {
      start: mine(() => (this.begunAt = this.signAt = this.clock.now())),
      word: (char, name) => {
        // Some voices say `sentence` too, and that is no word.
        if (turn !== this.turn || name === 'sentence') return;
        this.begunAt ??= this.askedAt;
        this.signAt = this.clock.now();
        this.char = char;
        this.to.word(this.index, this.from + char);
      },
      end: mine(() => this.ended()),
      error: (kind) => turn === this.turn && this.failed(kind),
    });
  }

  /** The text that the browser has. */
  private part = () => this.list[this.index].text.slice(this.from, this.until);

  private ended() {
    this.out = false;
    const took = this.clock.now() - this.askedAt;
    // Some browsers say `end` at once when they cannot speak, or when the voice does not know the letters. That was not read.
    if (took < shortest(this.part(), this.rate)) return this.wrong('silent');
    this.spoken(took);
  }

  private spoken(took: number) {
    this.tries = this.duds = 0;
    this.lasted = null;
    this.took += took;
    const { text } = this.list[this.index];
    if (this.until < text.length) {
      this.from = this.until + (text[this.until] === ' ' ? 1 : 0);
      this.silence();
      return this.say();
    }
    const { turn } = this;
    this.to.heard(this.index, this.took);
    if (turn === this.turn) this.next();
  }

  private next() {
    const { pause } = this.list[this.index];
    if (!this.list[this.index + 1]) {
      this.silence();
      // The last one was not spoken, so this is not the end of the article.
      if (this.duds) return this.giveUp('silent');
      this.set('idle');
      return this.to.ended();
    }
    this.silence();
    this.index++;
    this.fresh();
    const { turn } = this;
    this.to.sentence(this.index, false);
    if (turn === this.turn) this.say(this.clock.hidden() ? 0 : pause / this.rate);
  }

  private failed(kind: string) {
    this.out = false;
    if (kind === 'not-allowed') return this.giveUp('blocked');
    // Something else in the browser took the voice away.
    if (kind === 'canceled' || kind === 'interrupted') return this.tries++ < 2 ? this.again() : this.pause();
    this.wrong(kind === 'network' ? 'network' : 'silent');
  }

  /** It was not spoken: once more, then the next sentence, because it can be only this one that the voice does not know. */
  private wrong(fault: Fault) {
    if (this.tries++ < 1) return this.again();
    if (fault === 'network') return this.giveUp(fault);
    this.leaveOut();
  }

  private leaveOut() {
    if (!this.duds++) this.firstDud = this.index;
    if (this.duds >= DUDS) this.giveUp('silent');
    else this.next();
  }

  private again() {
    this.silence();
    // Also when there was nothing to cancel, it needs a moment.
    this.cancelled = this.clock.now();
    this.say();
  }

  private giveUp(fault: Fault) {
    this.silence();
    this.set('paused');
    // Another voice begins with the first sentence that nobody heard.
    if (this.duds && this.index !== this.firstDud) this.to.sentence((this.index = this.firstDud), false);
    this.to.fault(fault);
  }

  /** Looks if the voice still speaks. Call it too when the page is seen again. */
  look() {
    if (this.state !== 'playing' || !this.out) return;
    const now = this.clock.now();
    const left = this.part().slice(this.char);
    const slow = slowest(left, this.rate);
    const speaking = this.box.speaking();
    // A voice can speak and not say that it began.
    if (this.begunAt === null && now - this.askedAt > START + (speaking ? slow : 0)) return this.tries++ < 1 ? this.again() : this.giveUp('silent');
    if (this.begunAt === null || speaking) this.quietAt = null;
    else this.quietAt ??= now;
    if (this.quietAt !== null && now - this.quietAt >= LOOK) {
      this.out = false;
      return this.wentQuiet(left, this.quietAt);
    }
    if (this.begunAt !== null && now - this.signAt > START + slow) return this.tryAgain();
    this.later(LOOK, () => this.look());
  }

  /** It speaks no more, and nobody said the end. Either that got lost, or something cut the voice off. The time says which. */
  private wentQuiet(left: string, at: number) {
    const spoke = at - this.signAt;
    const all = at - this.askedAt;
    const whole = spoke >= (left.length * QUICK) / this.rate;
    // Twice the same time is a very quick voice, and no accident.
    const same = this.lasted !== null && Math.abs(this.lasted - all) < SAME_TIME && all >= shortest(this.part(), this.rate);
    if (whole || same) return this.spoken(all);
    this.lasted = all;
    this.tryAgain();
  }

  private tryAgain() {
    if (this.tries++ < 2) this.again();
    else this.leaveOut();
  }
}
