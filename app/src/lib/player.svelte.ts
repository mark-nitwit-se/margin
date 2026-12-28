import { Speaker, type Fault, type State } from './speaker';
import { baseOf, isSameVoice, readChosen, voiceFor, type ChosenVoice, type Utterance } from './speech';

/** The voices that the user chose, by language. They stay on this device, because another one has other voices. They stay after a sign-out, like the theme. */
const KEY = 'margin.voice';

export interface Listener {
  /** This sentence is the current one now. `jumped`: it does not follow what was heard before. */
  sentence(u: Utterance, jumped: boolean): void;
  /** The voice is at this character of the sentence. */
  word(u: Utterance, char: number): void;
  /** This sentence was spoken to its end, and took this many milliseconds. */
  heard(u: Utterance, last: boolean, ms: number): void;
  /** It speaks no more: a pause, a stop, or the end of the article. */
  quiet(state: 'paused' | 'idle', atEnd: boolean): void;
}

const synth: SpeechSynthesis | undefined = typeof SpeechSynthesisUtterance === 'undefined' ? undefined : globalThis.speechSynthesis;

function stored(): Record<string, ChosenVoice> {
  try {
    return readChosen(localStorage.getItem(KEY));
  } catch {
    return {};
  }
}

/** Reads aloud with the voices of the device. The only place that uses `speechSynthesis`. The order of what it does is in `speaker.ts`. */
class Player {
  readonly supported = !!synth;
  state = $state<State>('idle');
  /** Why it does not speak. The user can do something about each of them. */
  fault = $state<Fault | null>(null);
  voices = $state.raw<SpeechSynthesisVoice[]>([]);
  rate = $state(1);
  /** Also voices that send the text away. */
  online = $state(false);
  /** The current sentence. */
  index = $state(0);
  count = $state(0);
  /** The language of the current sentence, or null. */
  lang = $state<string | null>(null);
  private chosen = $state.raw(stored());
  readonly voice = $derived(voiceFor(this.voices, this.lang, this.chosen, this.online, navigator.languages));

  private list: readonly Utterance[] = [];
  private listener: Listener | null = null;
  /** Chrome forgets the `end` of a sentence that nobody holds. Nothing reads this: `protected`, so that the compiler does not call it unused. */
  protected saying: SpeechSynthesisUtterance | null = null;
  private speaker = new Speaker<Utterance, SpeechSynthesisVoice>(
    {
      voice: (u) => voiceFor(this.voices, u.lang, this.chosen, this.online, navigator.languages),
      noVoices: () => {
        this.loadVoices();
        return !this.voices.length;
      },
      speak: (text, voice, rate, on) => {
        const say = new SpeechSynthesisUtterance(text);
        say.voice = voice;
        say.lang = voice.lang;
        say.rate = rate;
        say.onstart = on.start;
        say.onboundary = (e) => on.word(e.charIndex, e.name);
        say.onend = on.end;
        say.onerror = (e) => on.error(e.error);
        this.saying = say;
        // Another page can have left it in a pause.
        synth!.resume();
        synth!.speak(say);
      },
      cancel: () => {
        this.saying = null;
        synth!.cancel();
      },
      speaking: () => synth!.speaking,
    },
    {
      now: () => performance.now(),
      after: (ms, run) => setTimeout(run, ms),
      drop: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout> | undefined),
      hidden: () => document.hidden,
    },
    {
      state: (state) => {
        this.state = state;
        if (state === 'playing') this.fault = null;
        // The end of the article says so itself.
        else if (state === 'paused') this.listener?.quiet('paused', false);
      },
      sentence: (index, jumped) => {
        this.index = index;
        this.lang = this.list[index].lang;
        this.listener?.sentence(this.list[index], jumped);
      },
      word: (index, char) => this.listener?.word(this.list[index], char),
      heard: (index, ms) => this.listener?.heard(this.list[index], index === this.list.length - 1, ms),
      ended: () => this.close(true),
      fault: (fault) => (this.fault = fault),
    },
  );

  constructor() {
    if (!synth) return;
    this.loadVoices();
    // Not `onvoiceschanged`: Safari has no events here in some versions, and `noVoices` asks again.
    synth.addEventListener?.('voiceschanged', () => this.loadVoices());
    // The speech of some browsers goes on after the page is gone.
    addEventListener('pagehide', () => this.stop());
    document.addEventListener('visibilitychange', () => !document.hidden && this.speaker.look());
  }

  loadVoices() {
    const voices = synth?.getVoices() ?? [];
    if (voices.length !== this.voices.length || voices.some((v, i) => !isSameVoice(v, this.voices[i]))) {
      this.voices = voices;
      if (this.fault === 'voice' && this.voice) this.fault = null;
    }
  }

  /** Reads these sentences from this one on. Call it in the handler of a click or a key, or the browser may refuse. */
  play(list: readonly Utterance[], index: number, listener: Listener) {
    if (!synth) return;
    this.loadVoices();
    this.list = list;
    this.count = list.length;
    this.listener = listener;
    this.speaker.play(list, index);
  }

  /** The article was made again. The voice goes on if the text of the sentences is the same. */
  take(list: readonly Utterance[], index: number) {
    if (this.state === 'idle') return;
    this.list = list;
    this.count = list.length;
    this.index = index;
    this.speaker.take(list, index);
  }

  pause() {
    this.speaker.pause();
  }

  resume() {
    this.speaker.resume();
  }

  step(by: 1 | -1) {
    this.speaker.step(by);
  }

  setRate(rate: number) {
    this.rate = rate;
    this.speaker.setRate(rate);
  }

  setOnline(online: boolean) {
    if (online === this.online) return;
    const before = this.voice;
    this.online = online;
    this.changed(before);
  }

  /** For the language of the current sentence, on this device. */
  setVoice(voice: SpeechSynthesisVoice) {
    const before = this.voice;
    this.chosen = { ...this.chosen, [baseOf(this.lang)]: { voiceURI: voice.voiceURI, name: voice.name, lang: voice.lang } };
    try {
      localStorage.setItem(KEY, JSON.stringify(this.chosen));
    } catch {
      // Without storage it is the voice until the page closes.
    }
    this.changed(before);
  }

  private changed(before: SpeechSynthesisVoice | null) {
    if (this.voice === before) return;
    this.fault = null;
    this.speaker.renew();
  }

  stop() {
    this.close(false);
  }

  /** The same, and nobody hears of it: the text or the user is gone. */
  drop() {
    this.listener = null;
    this.close(false);
  }

  private close(atEnd: boolean) {
    const { listener } = this;
    const open = this.state !== 'idle' || atEnd;
    this.speaker.stop();
    this.state = 'idle';
    this.fault = null;
    this.listener = null;
    this.list = [];
    if (open) listener?.quiet('idle', atEnd);
  }
}

export const player = new Player();
