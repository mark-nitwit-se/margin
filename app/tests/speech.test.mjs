import assert from 'node:assert/strict';
import { test } from 'node:test';
import { guessLanguage } from '../src/lib/language.ts';
import { heardPlace, runFrom, spokenPlace } from '../src/lib/place.ts';
import { Speaker } from '../src/lib/speaker.ts';
import { divide, faster, followTop, LONGEST, nextRate, offsetOf, PAUSE, readChosen, readRate, sentenceAt, slower, Splitter, startsAtPicked, voiceFor, voiceGroups } from '../src/lib/speech.ts';

// ------------------------------------------------------------ sentences

/** The sentences of one block. Each one must be the same text in the source, whatever the white space is. */
function split(source, at = 0) {
  const s = new Splitter();
  s.text(source, at, null);
  const list = s.done();
  check(source, list, at);
  return list.map((u) => u.text);
}
function check(source, list, at = 0) {
  let last = 0;
  for (const u of list) {
    const plain = (t) => t.replace(/[\u00ad\u200b\u2060\ufeff]/g, '').replace(/\s+/g, ' ');
    assert.equal(plain(source.slice(u.start - at, u.end - at)), u.text);
    assert.ok(u.start >= last && u.end > u.start);
    assert.equal(offsetOf(u, 0), u.start);
    assert.equal(offsetOf(u, 9999), u.end - 1);
    last = u.end;
  }
}

test('sentences end at a full stop, a question and an exclamation mark', () => {
  assert.deepEqual(split('One here. Two here? Three here! Four'), ['One here.', 'Two here?', 'Three here!', 'Four']);
  assert.deepEqual(split('What?! Really.'), ['What?!', 'Really.']);
});

test('an abbreviation does not end a sentence', () => {
  for (const one of [
    'Some fruit, e.g. apples, is red.',
    'Dr. Smith met Mrs. Jones.',
    'The U.S. Army and the U.S. government.',
    'J. R. R. Tolkien wrote it.',
    'See Fig. 3 and p. 12 of No. 5.',
    'On Jan. 5 it began.',
    'Apples, pears, etc. are fruit.',
    'Smith et al. (2019) say so.',
    'Det gäller t.ex. äpplen och bl.a. päron.',
  ])
    assert.deepEqual(split(one), [one]);
  assert.deepEqual(split('They said no. Then they left.'), ['They said no.', 'Then they left.']);
  assert.deepEqual(split('It was in 2019. The next year was better.'), ['It was in 2019.', 'The next year was better.']);
});

test('numbers and addresses stay whole', () => {
  assert.deepEqual(split('It costs 3.5 dollars at example.com today. Yes.'), ['It costs 3.5 dollars at example.com today.', 'Yes.']);
  assert.deepEqual(split('1. First of all. 2. Second.'), ['1. First of all.', '2. Second.']);
});

test('dots in a row', () => {
  assert.deepEqual(split('Well... maybe so. Well... Maybe not. And… then'), ['Well... maybe so.', 'Well...', 'Maybe not.', 'And… then']);
});

test('quotes, brackets and footnotes after the end belong to the sentence', () => {
  assert.deepEqual(split('She said "Go." He went. (It was late.) “Oh!” They slept.'), ['She said "Go."', 'He went.', '(It was late.)', '“Oh!”', 'They slept.']);
  assert.deepEqual(split('"Stop!" he said.'), ['"Stop!" he said.']);
  assert.deepEqual(split('A fact.[12] Another.[3][4] End.'), ['A fact.[12]', 'Another.[3][4]', 'End.']);
  assert.deepEqual(split('Il dit : « Oui. » Elle part.'), ['Il dit : « Oui. »', 'Elle part.']);
});

test('scripts without spaces', () => {
  assert.deepEqual(split('今日は天気です。明日は雨です！「はい。」そう。'), ['今日は天気です。', '明日は雨です！', '「はい。」', 'そう。']);
  assert.deepEqual(split('यह एक है। यह दो है।'), ['यह एक है।', 'यह दो है।']);
  const long = split('字'.repeat(150));
  assert.deepEqual(long.map((t) => t.length), [60, 54, 36]);
  // A syllable of Korean takes as long, and there are spaces to divide at.
  for (const t of split('안녕하세요 여러분 '.repeat(30))) assert.ok(t.length <= 75 && !t.endsWith('안'), t);
  // A character of two halves is never divided.
  for (const t of split('a' + '𠀀'.repeat(300) + '字')) assert.equal(t, t.toWellFormed());
});

test('white space of the source, and signs that nobody hears', () => {
  assert.deepEqual(split('\n   One\n     line.\u00a0 Two\u00adfold.  \n', 40), ['One line.', 'Twofold.']);
  // It is white space for a regular expression, and it can be in the middle of a word.
  assert.deepEqual(split('Two\ufefffold.'), ['Twofold.']);
  assert.deepEqual(split(' \n '), []);
  assert.deepEqual(split('* * *'), []);
  assert.deepEqual(split('—'), []);
});

test('a long sentence is divided at a comma or a space, and never in a word', () => {
  const words = Array.from({ length: 300 }, (_, i) => `word${i}`);
  for (const source of [words.join(' '), words.join(', '), words.map((w, i) => (i % 12 ? w : w + ';')).join(' ')]) {
    const parts = split(source);
    assert.ok(parts.length > 5);
    for (const p of parts) assert.ok(p.length <= LONGEST);
    assert.equal(parts.join(' '), source);
  }
  const parts = split(words.map((w, i) => (i % 12 ? w : w + ';')).join(' '));
  assert.ok(parts.slice(0, -1).every((p) => p.endsWith(';')));
  const word = 'x'.repeat(80);
  assert.deepEqual(split(`Before it all began ${word} and after it.`), ['Before it all began', `${word} and after it.`]);
});

test('a slow voice gets less at once', () => {
  const text = 'word '.repeat(22).trim();
  assert.equal(divide(text, 0, text.length), text.length);
  assert.equal(divide(text, 0, text.length, 3), text.length);
  assert.equal(divide(text, 0, text.length, 0.75), 64);
  assert.equal(divide(text, 0, text.length, 0.5), 54);
  assert.equal(divide('字'.repeat(60), 0, 60, 0.5), 30);
});

/** The sentences, and that each spoken character comes from the same one in the source. */
function spokenOf(source) {
  const s = new Splitter();
  s.text(source, 0, null);
  const list = s.done();
  for (const u of list) for (let i = 0; i < u.text.length; i++) assert.match(source[offsetOf(u, i)], u.text[i] === ' ' ? /\s/ : new RegExp(`^[${u.text[i].replace(/[\\\]^-]/g, '\\$&')}]$`));
  return list.map((u) => u.text);
}

test('only the host of an address is spoken', () => {
  assert.deepEqual(spokenOf('See https://www.example.com/a/b-c?d=1&e=2#f. It is good.'), ['See example.com.', 'It is good.']);
  assert.deepEqual(spokenOf('Go to www.example.org/x, or http://user@sub.example.com:8080/y (now).'), ['Go to example.org, or sub.example.com (now).']);
  assert.deepEqual(spokenOf('It is at example.com/path/to/it?x=y today.'), ['It is at example.com today.']);
  assert.deepEqual(spokenOf('Only example.com and and/or stay, as does 3.5/4.'), ['Only example.com and and/or stay, as does 3.5/4.']);
  assert.deepEqual(spokenOf('https://example.com/a'), ['example.com']);
  assert.deepEqual(spokenOf('見て https://example.com/a。次です。'), ['見て example.com。', '次です。']);
  assert.deepEqual(spokenOf(`Long: https://example.com/${'a1b2/'.repeat(100)} end.`), ['Long: example.com end.']);
  // The mark goes to the end of what was said, and the next sentence is where it was.
  const source = 'At https://example.com/abc now. Then.';
  const s = new Splitter();
  s.text(source.slice(0, 12), 0, 'en');
  s.text(source.slice(12, 27), 12, 'fr');
  s.text(source.slice(27), 27, 'en');
  const list = s.done();
  assert.deepEqual(list.map((u) => [u.text, u.start, u.end, u.lang]), [['At example.com now.', 0, 31, 'fr'], ['Then.', 32, 37, 'en']]);
});

test('a word that nobody can say is left out', () => {
  const key = 'x9'.repeat(41);
  assert.deepEqual(spokenOf(`The key ${key} is long.`), ['The key is long.']);
  assert.deepEqual(spokenOf(key), []);
  assert.deepEqual(spokenOf(`${'x'.repeat(80)} stays.`), [`${'x'.repeat(80)} stays.`]);
  assert.equal(spokenOf('字'.repeat(100)).join('').length, 100);
});

test('blocks, line breaks and languages', () => {
  const s = new Splitter();
  s.text('A heading', 0, null);
  s.stop(PAUSE.heading);
  s.text('Item one', 9, null);
  s.stop(PAUSE.item);
  s.stop(PAUSE.block);
  s.text('A line', 17, 'en');
  s.line(23);
  s.text('goes on', 23, 'en');
  s.line(30);
  s.line(30);
  s.text('New ', 30, 'en');
  s.text('mots en français ici', 34, 'fr');
  s.text(' end.', 54, 'en');
  const list = s.done();
  assert.deepEqual(
    list.map((u) => [u.text, u.start, u.end, u.pause, u.lang]),
    [
      ['A heading', 0, 9, PAUSE.heading, null],
      ['Item one', 9, 17, PAUSE.item, null],
      ['A line goes on', 17, 30, PAUSE.block, 'en'],
      ['New mots en français ici end.', 30, 59, 0, 'fr'],
    ],
  );
  assert.equal(offsetOf(list[2], 7), 23);
  assert.equal(sentenceAt(list, 0), 0);
  assert.equal(sentenceAt(list, 8), 0);
  assert.equal(sentenceAt(list, 9), 1);
  assert.equal(sentenceAt(list, 59), 4);
});

test('a word can be divided over elements', () => {
  const s = new Splitter();
  s.text('One wo', 0, null);
  s.text('rd. Tw', 6, null);
  s.text('o.', 12, null);
  assert.deepEqual(s.done().map((u) => u.text), ['One word.', 'Two.']);
});

test('30,000 words do not take long', () => {
  const source = Array.from({ length: 30_000 }, (_, i) => (i % 14 === 13 ? 'word.' : i % 14 ? 'word' : 'Word')).join(' ');
  const start = performance.now();
  assert.equal(split(source).length, 2143);
  assert.ok(performance.now() - start < 1000);
});

// ------------------------------------------------------------ the view, the speed and the place

test('the view follows when the sentence leaves the upper part', () => {
  assert.equal(followTop({ top: 100, bottom: 160 }, 800, 1000), null);
  assert.equal(followTop({ top: 500, bottom: 570 }, 800, 1000), 1000 + 500 - 200);
  assert.equal(followTop({ top: -30, bottom: 40 }, 800, 1000), 770);
  assert.equal(followTop({ top: -30, bottom: 40 }, 800, 50), 0);
  // Higher than the view: its beginning is enough.
  assert.equal(followTop({ top: 60, bottom: 700 }, 800, 0), null);
  assert.equal(followTop({ top: 700, bottom: 1400 }, 800, 0), 700 - 64);
});

test('the speed', () => {
  assert.deepEqual([1, 1.25, 1.5, 2, 0.75, 3, 1.75, 0.5].map(nextRate), [1.25, 1.5, 2, 0.75, 1, 1, 2, 1]);
  assert.equal(faster(3), 3);
  assert.equal(faster(1), 1.25);
  assert.equal(slower(0.5), 0.5);
  assert.equal(slower(1.1), 1);
  assert.deepEqual([undefined, 'x', 0, 99, 1.5].map(readRate), [1, 1, 1, 1, 1.5]);
});

test('the paragraph of the arrow keys', () => {
  // [picked, the voice last started or stopped, playing, now] in seconds.
  const starts = (picked, turned, playing, now) => startsAtPicked(picked * 1000, turned * 1000, playing, now * 1000);
  assert.ok(starts(5, -Infinity, false, 100), 'before the first start, however long ago');
  assert.ok(!starts(-Infinity, -Infinity, false, 100), 'none');
  assert.ok(starts(12, 10, true, 13), 'just now, while it speaks');
  assert.ok(!starts(12, 10, true, 22), 'the key is a pause again');
  assert.ok(!starts(12, 22, false, 23), 'chosen before the pause');
  assert.ok(starts(25, 22, false, 60), 'chosen in the pause');
  assert.ok(!starts(9.9, 10, true, 10.5), 'the start was there already');
});

// ------------------------------------------------------------ what is read

/** An article of 100 lines of 100 pixels, and a view of 10 lines. Each step hears the lines `from` to `to`, `ms` for each. */
function listenTo(steps, furthest = 0) {
  const way = { max: 9000, height: 1000 };
  let progress = null;
  let run;
  for (const { from, to, ms, goesOn } of steps) {
    if (!goesOn) run = runFrom(from * 100, way);
    for (let line = from; line <= to; line++) {
      progress = spokenPlace(line * 100, way);
      run.ms += ms;
      furthest = Math.max(furthest, heardPlace(run, (line + 1) * 100, line === 99, furthest, way) ?? 0);
    }
  }
  return { progress, furthest };
}

test('what was heard is read, from where the user was', () => {
  assert.deepEqual(listenTo([{ from: 0, to: 0, ms: 4000 }]).furthest, 0, 'less than 5 seconds');
  assert.equal(listenTo([{ from: 0, to: 1, ms: 3000 }]).furthest, 200 / 9000);
  assert.equal(listenTo([{ from: 0, to: 44, ms: 3000 }]).furthest, 0.5, 'from the top');
  assert.deepEqual(listenTo([{ from: 0, to: 99, ms: 3000 }]).furthest, 1, 'all of it');
  assert.equal(listenTo([{ from: 47, to: 53, ms: 3000 }], 0.5).furthest, 0.6, 'on from the furthest place');
  assert.equal(listenTo([{ from: 54, to: 62, ms: 3000 }], 0.5).furthest, 0.7, 'less than a screen after it');
});

test('a look ahead with the voice is not read', () => {
  // The key End, then the voice.
  const end = listenTo([{ from: 90, to: 95, ms: 3000 }]);
  assert.equal(end.furthest, 0);
  assert.ok(end.progress > 0.9 && end.progress < 0.98);
  assert.equal(listenTo([{ from: 90, to: 99, ms: 3000 }]).furthest, 0, 'also to the end of the text');
  // Each press is a new run.
  const next = Array.from({ length: 100 }, (_, line) => ({ from: line, to: line, ms: line === 99 ? 9000 : 200 }));
  assert.equal(listenTo(next).furthest, 0, '"Next" to the last sentence');
  assert.equal(listenTo([{ from: 0, to: 0, ms: 3000 }, { from: 1, to: 1, ms: 3000 }]).furthest, 0, 'two runs do not add up');
  assert.equal(listenTo([{ from: 0, to: 0, ms: 3000 }, { from: 1, to: 1, ms: 3000, goesOn: true }]).furthest, 200 / 9000, 'a pause does not end a run');
  assert.equal(listenTo([{ from: 60, to: 70, ms: 3000 }], 0.5).furthest, 0.5, 'more than a screen after the furthest place');
});

test('the place of the voice', () => {
  const way = { max: 9000, height: 1000 };
  const heard = (bottom, last, way) => heardPlace({ start: 0, ms: 5000 }, bottom, last, 0, way);
  assert.equal(spokenPlace(4500, way), 0.5);
  assert.equal(heard(4590, false, way), 0.51);
  // Below the last position of the scroll, the text goes on, so the document stays in "Continue reading".
  assert.ok(spokenPlace(9800, way) < 0.98);
  assert.equal(heard(9800, false, way), 0.999);
  assert.equal(heard(9900, true, way), 1);
  // All of it is on the screen: only the end is a place.
  const small = { max: 0, height: 1000 };
  assert.equal(spokenPlace(10, small), null);
  assert.equal(runFrom(500, small).start, 0);
  assert.equal(heard(10, false, small), null);
  assert.equal(heard(10, true, small), 1);
  // An image that is still to come.
  assert.equal(spokenPlace(4500, { max: 9000, height: 1000, gaps: [{ top: 100, missing: 1000 }] }), 0.55);
});

// ------------------------------------------------------------ the voices

const voice = (name, lang, more = {}) => ({ name, lang, voiceURI: name, localService: true, default: false, ...more });
const VOICES = [voice('Albert', 'en-US'), voice('Alva', 'sv-SE', { default: true }), voice('Daniel', 'en-GB'), voice('Samantha', 'en-US'), voice('Google US English', 'en-US', { localService: false }), voice('Google français', 'fr-FR', { localService: false })];
const chosen = (name) => VOICES.find((v) => v.name === name);
const pick = (lang, chosen = {}, online = false, languages = ['sv-SE', 'en-US']) => voiceFor(VOICES, lang, chosen, online, languages)?.name;

test('the voice for a language', () => {
  assert.equal(pick(null), 'Alva');
  assert.equal(pick('en'), 'Samantha');
  assert.equal(pick('en-GB'), 'Daniel');
  assert.equal(pick('en_gb'), 'Daniel');
  assert.equal(pick('en', { en: chosen('Albert') }), 'Albert');
  assert.equal(pick('en', { en: { voiceURI: 'gone', name: 'gone', lang: 'en-US' } }), 'Samantha');
  assert.equal(pick(null, { '': chosen('Daniel') }), 'Daniel');
  assert.equal(pick('constructor'), 'Alva');
});

test('the default voice counts only if there is one', () => {
  // As in Safari.
  const all = [voice('Majed', 'ar-001'), ...VOICES].map((v) => ({ ...v, default: true }));
  const of = (list, lang, languages) => voiceFor(list, lang, {}, false, languages)?.name;
  assert.equal(of(all, null, ['en-US']), 'Samantha');
  assert.equal(of(all, null, ['sv-SE', 'en-US']), 'Alva');
  assert.equal(of(all, 'en-GB', ['sv-SE']), 'Daniel');
  assert.equal(of(all, 'xx', ['en-GB']), 'Daniel');
  // Two of them, and no voice for the user.
  const two = VOICES.map((v) => ({ ...v, default: v.name === 'Daniel' || v.name === 'Alva' }));
  assert.equal(of(two, null, ['fi']), 'Alva');
  assert.equal(of(two, 'en', ['fi']), 'Daniel');
  // One, but it sends the text away.
  assert.equal(of(VOICES.map((v) => ({ ...v, default: v.name === 'Google français' })), null, ['en-US']), 'Samantha');
});

test('two voices with one address', () => {
  const list = [voice('One', 'en-US', { voiceURI: 'x' }), voice('Two', 'en-US', { voiceURI: 'x' }), voice('Two', 'en-GB', { voiceURI: 'x' })];
  assert.equal(voiceFor(list, 'en', { en: list[2] }, false, []), list[2]);
  assert.equal(voiceFor(list, 'en', { en: { ...list[1], name: 'Renamed' } }, false, []), list[0]);
});

test('the language of a text that does not say it', () => {
  const texts = {
    en: 'The council said that it was not aware of the plans, but they have now been sent to the people who live in this part of the city.',
    sv: 'Kommunen säger att den inte kände till planerna, men de har nu skickats till dem som bor i den här delen av staden och är för förslaget.',
    da: 'Kommunen siger, at den ikke kendte til planerne, men hvis nogle af dem blev sendt ud efter mødet, kunne det også være en fejl, og meget er uklart.',
    no: 'Kommunen sier at den ikke kjente til planene, men hvis noen av dem ble sendt ut etter møtet, kunne det også være en feil, og mye er uklart.',
    de: 'Die Stadt sagt, dass sie nicht von den Plänen wusste, aber sie sind jetzt an die Menschen verschickt, die in diesem Teil der Stadt wohnen und für das Projekt sind.',
    nl: 'De gemeente zegt dat het niet op de hoogte was van de plannen, maar die zijn nu naar de mensen gestuurd die in dit deel van de stad wonen.',
    fr: 'La ville dit que les plans ne sont pas connus, mais ils ont été envoyés aux gens qui vivent dans cette partie de la ville et une réunion est prévue.',
    es: 'La ciudad dice que no conocía los planes, pero que se han enviado a las personas que viven en esta parte de la ciudad y que una reunión es posible.',
    pt: 'A cidade diz que não conhecia os planos, mas que foram enviados para as pessoas que vivem em uma parte da cidade e que uma reunião é possível.',
    it: 'La città dice che non conosceva i piani, ma che sono stati inviati alle persone che vivono in questa parte della città e che una riunione è possibile per il futuro.',
    pl: 'Miasto mówi, że nie znało planów, ale zostały one wysłane do ludzi, którzy mieszkają w tej części miasta, i to jest dobre dla nich, bo się martwią.',
    fi: 'Kaupunki sanoo, että se ei tuntenut suunnitelmia, mutta ne on nyt lähetetty ihmisille, ja kun kokous on ohi, hän voi myös kertoa niistä.',
    ru: 'Город сообщает, что не знал о планах, но они были отправлены жителям.',
    uk: 'Місто повідомляє, що не знало про плани, але їх надіслали мешканцям цієї частини.',
    ja: '市は計画を知らなかったと述べたが、住民には送られた。',
    zh: '市政府表示不知道这些计划，但已经发给居民。',
    ko: '시는 계획을 몰랐다고 말했지만 주민들에게 보냈다.',
  };
  for (const [lang, text] of Object.entries(texts)) assert.equal(guessLanguage(text), lang, lang);
  // A quote in another language changes nothing.
  assert.equal(guessLanguage(`${texts.en} ${texts.en} «Город сообщает, что не знал.»`), 'en');
  for (const text of ['', '12 + 30', 'Hello World', 'npm install margin']) assert.equal(guessLanguage(text), null, text);
  const long = performance.now();
  assert.equal(guessLanguage(texts.sv.repeat(5000)), 'sv');
  assert.ok(performance.now() - long < 200);
});

test('a voice that sends the text away is never taken without the switch', () => {
  assert.equal(pick('fr'), 'Alva');
  assert.equal(pick('fr', {}, true), 'Google français');
  assert.equal(pick('en', { en: chosen('Google US English') }), 'Samantha');
  assert.equal(pick('en', { en: chosen('Google US English') }, true), 'Google US English');
  assert.equal(pick('en', {}, true), 'Samantha');
  const online = VOICES.filter((v) => !v.localService);
  assert.equal(voiceFor(online, 'en', {}, false, ['en']), null);
  assert.equal(voiceFor([], 'en', {}, true, ['en']), null);
});

test('the menu of voices', () => {
  const groups = voiceGroups(VOICES, 'en', false, ['sv-SE'], (l) => l);
  assert.deepEqual(groups.map((g) => [g.name, g.voices.map((v) => v.name)]), [['en', ['Daniel', 'Samantha', 'Albert']], ['sv', ['Alva']]]);
  assert.deepEqual(voiceGroups(VOICES, null, true, [], (l) => l).map((g) => g.name), ['en', 'fr', 'sv']);
});

test('the chosen voices of the device', () => {
  const en = { voiceURI: 'x', name: 'X', lang: 'en-US' };
  assert.deepEqual(readChosen(JSON.stringify({ en, sv: 3, fr: 'x', de: { name: 'X' } })), { en });
  for (const bad of [null, '', '[]', 'x', '3', 'null']) assert.deepEqual(readChosen(bad), {});
});

// ------------------------------------------------------------ the speaker

/** A synthesizer with a clock of its own. `mode` says what is wrong with it. */
function stage(texts, { mode = {}, voices = true } = {}) {
  let now = 0;
  let timers = [];
  let id = 0;
  const after = (ms, run) => {
    timers.push({ at: now + Math.max(0, ms), run, id: ++id });
    return id;
  };
  const drop = (t) => (timers = timers.filter((x) => x.id !== t));
  const log = [];
  const said = [];
  const jumps = [];
  const took = [];
  let queue = 0;
  let most = 0;
  let speaking = false;
  let cancelled = -Infinity;
  let mine = [];
  let old = null;
  const has = { voices, mode, ms: 60 };
  const box = {
    voice: () => (has.voices ? 'v' : null),
    noVoices: () => !has.voices,
    speaking: () => speaking,
    cancel() {
      mine.forEach(drop);
      mine = [];
      if (speaking || queue) box.on?.error('interrupted');
      queue = 0;
      speaking = false;
      cancelled = now;
      // The end of what was cancelled can come when the next one speaks already.
      if (has.mode.lateEnd && old) after(has.mode.lateEnd, old.end);
    },
    speak(text, v, rate, on) {
      old = on;
      said.push(text);
      most = Math.max(most, ++queue);
      box.on = on;
      const m = has.mode;
      // Some browsers drop what comes right after a cancel.
      if (now - cancelled < 20 || m.dead) return void (queue = 0);
      const time = (text.length * has.ms) / Math.min(rate, m.topRate ?? 9);
      const later = (ms, run) => mine.push(after(ms, run));
      let cut = Infinity;
      if (m.dud?.(text)) return later(m.dudAfter ?? 0, () => ((queue = 0), on.end()));
      if (m.error) return later(5, () => ((queue = 0), on.error(m.error)));
      later(10, () => {
        speaking = true;
        if (!m.noStart) on.start();
      });
      if (m.words) for (let i = 0; i < text.length; i += 5) later(10 + (i * has.ms) / rate, () => !has.mode.stuck && now < cut && on.word(i));
      if (m.sentences) later(11, () => on.word(0, 'sentence'));
      if (m.cutAt) later(m.cutAt, () => ((speaking = false), (queue = 0), (cut = now)));
      later(10 + time, () => {
        if (has.mode.stuck || now > cut) return;
        queue = 0;
        speaking = false;
        if (!has.mode.noEnd) on.end();
      });
    },
  };
  const list = texts.map((text) => ({ text, pause: 0 }));
  const speaker = new Speaker(box, { now: () => now, after, drop, hidden: () => !!has.hidden }, {
    state: (s) => log.push(s),
    sentence: (i, jumped) => (log.push(`>${i}`), jumps.push(jumped ? i : -1)),
    word: (i, c) => has.logWords && log.push(`w${i}:${c}`),
    heard: (i, ms) => (log.push(`heard ${i}`), took.push(ms)),
    ended: () => log.push('ended'),
    fault: (f) => log.push(`fault ${f}`),
  });
  const run = (ms) => {
    const end = now + ms;
    for (;;) {
      timers.sort((a, b) => a.at - b.at || a.id - b.id);
      if (!timers.length || timers[0].at > end) break;
      const t = timers.shift();
      now = t.at;
      t.run();
    }
    now = end;
  };
  return { speaker, list, log, said, jumps, took, run, has, most: () => most, now: () => now, timers: () => timers.length };
}
const TEXTS = ['The first sentence.', 'The second sentence.', 'The third sentence.'];

test('one sentence at a time, to the end', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 0);
  // The first one is spoken at once: Safari allows it only in the event of the user.
  assert.deepEqual(s.said, [TEXTS[0]]);
  s.run(60_000);
  assert.deepEqual(s.log, ['playing', '>0', 'heard 0', '>1', 'heard 1', '>2', 'heard 2', 'idle', 'ended']);
  assert.equal(s.most(), 1);
  assert.equal(s.timers(), 0);
});

test('the pause after a block, shorter with a faster voice, and none in a hidden page', () => {
  const gap = (rate, hidden) => {
    const s = stage(TEXTS);
    s.has.hidden = hidden;
    s.list[0].pause = 600;
    s.speaker.setRate(rate);
    s.speaker.play(s.list, 0);
    const spoken = 10 + (TEXTS[0].length * 60) / rate;
    let ms = 0;
    s.run(spoken);
    while (s.said.length < 2 && ms < 5000) s.run((ms += 1) && 1);
    return Math.round(ms / 10) * 10;
  };
  assert.equal(gap(1, false), 600);
  assert.equal(gap(2, false), 300);
  assert.equal(gap(1, true), 0);
});

test('a pause of a minute, and the sentence begins again', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 0);
  s.run(300);
  s.speaker.pause();
  s.run(60_000);
  assert.deepEqual(s.log, ['playing', '>0', 'paused']);
  s.speaker.resume();
  s.run(1300);
  assert.deepEqual(s.said, [TEXTS[0], TEXTS[0], TEXTS[1]]);
  assert.deepEqual(s.log.slice(3), ['playing', '>0', 'heard 0', '>1']);
});

test('what comes right after a cancel waits a moment', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 0);
  s.run(200);
  for (let i = 0; i < 5; i++) s.speaker.step(1);
  s.speaker.step(-1);
  s.speaker.setRate(2);
  s.speaker.pause();
  s.speaker.resume();
  assert.equal(s.said.length, 1);
  s.run(100);
  assert.deepEqual(s.said, [TEXTS[0], TEXTS[1]]);
  s.run(60_000);
  // Nothing that was skipped was heard.
  assert.deepEqual(s.log.filter((l) => l.startsWith('heard')), ['heard 1', 'heard 2']);
});

test('steps stay in the article, also in a pause', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 1);
  s.speaker.pause();
  s.speaker.step(1);
  s.speaker.step(1);
  assert.equal(s.speaker.index, 2);
  s.speaker.step(-1);
  s.speaker.step(-1);
  s.speaker.step(-1);
  assert.equal(s.speaker.index, 0);
  assert.equal(s.speaker.state, 'paused');
  s.run(10_000);
  assert.equal(s.said.length, 1);
});

test('another speed or voice says the current sentence again', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 0);
  s.run(300);
  s.speaker.setRate(2);
  s.run(100);
  assert.deepEqual(s.said, [TEXTS[0], TEXTS[0]]);
  s.speaker.renew();
  s.run(100);
  assert.equal(s.said.length, 3);
  assert.ok(!s.log.includes('heard 0'));
  s.speaker.setRate(2);
  assert.equal(s.said.length, 3);
});

test('an end that never comes', () => {
  for (const words of [false, true]) {
    const s = stage(TEXTS, { mode: { noEnd: true, words } });
    s.speaker.play(s.list, 0);
    s.run(20_000);
    assert.deepEqual(s.said, TEXTS);
    assert.equal(s.log.at(-1), 'ended');
  }
});

test('a voice that falls silent in the middle says the sentence again', () => {
  for (const words of [false, true]) {
    const s = stage(TEXTS, { mode: { words } });
    s.speaker.play(s.list, 0);
    s.run(400);
    s.has.mode = { words, stuck: true };
    s.run(1000);
    s.has.mode = { words };
    s.run(9000);
    assert.equal(s.said[1], TEXTS[0]);
    assert.equal(s.log.filter((l) => l === 'heard 0').length, 1);
    s.run(20_000);
    assert.equal(s.log.at(-1), 'ended');
  }
});

test('the page is seen again after the computer slept', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 0);
  s.run(100);
  s.has.mode = { stuck: true };
  s.speaker.look();
  assert.equal(s.said.length, 1);
  s.run(30_000);
  assert.ok(s.said.length > 1);
});

test('a voice that does not say that it starts', () => {
  const s = stage(TEXTS, { mode: { noStart: true } });
  s.speaker.play(s.list, 0);
  s.run(20_000);
  assert.deepEqual(s.said, TEXTS);
  assert.equal(s.log.at(-1), 'ended');
});

test('a browser that says "end" at once has read nothing', () => {
  const s = stage([...TEXTS, 'Four of them.'], { mode: { dud: () => true } });
  s.speaker.play(s.list, 0);
  s.run(20_000);
  assert.ok(!s.log.some((l) => l.startsWith('heard') || l === 'ended'));
  assert.deepEqual(s.log.slice(-3), ['paused', '>0', 'fault silent']);
  assert.equal(s.speaker.index, 0);
  // One sentence alone is no end of the article either.
  const one = stage(['Alone here.'], { mode: { dud: () => true } });
  one.speaker.play(one.list, 0);
  one.run(20_000);
  assert.deepEqual(one.log, ['playing', '>0', 'paused', 'fault silent']);
});

test('a sentence that the voice does not know is left out', () => {
  const s = stage(TEXTS, { mode: { dud: (text) => text === TEXTS[1] } });
  s.speaker.play(s.list, 0);
  s.run(20_000);
  assert.deepEqual(s.said, [TEXTS[0], TEXTS[1], TEXTS[1], TEXTS[2]]);
  assert.deepEqual(s.log.filter((l) => l.startsWith('heard')), ['heard 0', 'heard 2']);
  assert.equal(s.log.at(-1), 'ended');
});

test('a voice that never starts', () => {
  const s = stage(TEXTS, { mode: { dead: true } });
  s.speaker.play(s.list, 0);
  s.run(20_000);
  assert.deepEqual(s.said, [TEXTS[0], TEXTS[0]]);
  assert.equal(s.log.at(-1), 'fault silent');
  s.has.mode = {};
  s.speaker.resume();
  s.run(20_000);
  assert.equal(s.log.at(-1), 'ended');
});

test('errors of the browser', () => {
  for (const [error, fault, tries] of [['not-allowed', 'blocked', 1], ['network', 'network', 2], ['synthesis-failed', 'silent', 6]]) {
    const s = stage(TEXTS, { mode: { error } });
    s.speaker.play(s.list, 0);
    s.run(20_000);
    assert.equal(s.log.at(-1), `fault ${fault}`, error);
    assert.equal(s.said.length, tries, error);
  }
  // Another page took the voice away, again and again.
  const s = stage(TEXTS, { mode: { error: 'interrupted' } });
  s.speaker.play(s.list, 0);
  s.run(20_000);
  assert.equal(s.said.length, 3);
  assert.equal(s.log.at(-1), 'paused');
});

test('voices that come late, or never', () => {
  const s = stage(TEXTS, { voices: false });
  s.speaker.play(s.list, 0);
  s.run(1000);
  assert.equal(s.said.length, 0);
  s.has.voices = true;
  s.run(200);
  assert.equal(s.said.length, 1);
  const none = stage(TEXTS, { voices: false });
  none.speaker.play(none.list, 0);
  none.run(10_000);
  assert.deepEqual(none.log, ['playing', '>0', 'paused', 'fault voice']);
  // The user stops while it waits.
  const stopped = stage(TEXTS, { voices: false });
  stopped.speaker.play(stopped.list, 0);
  stopped.run(500);
  stopped.speaker.stop();
  stopped.has.voices = true;
  stopped.run(5000);
  assert.equal(stopped.said.length, 0);
});

test('a stop from inside an event ends everything', () => {
  for (const at of ['heard 0', '>1']) {
    const s = stage(TEXTS);
    const push = s.log.push.bind(s.log);
    s.log.push = (l) => (push(l), l === at && s.speaker.stop(), 0);
    s.speaker.play(s.list, 0);
    s.run(20_000);
    assert.deepEqual(s.said, [TEXTS[0]]);
    assert.equal(s.log.at(-1), 'idle');
    assert.equal(s.timers(), 0);
  }
});

test('new sentences while it speaks', () => {
  const s = stage(TEXTS);
  s.speaker.play(s.list, 1);
  s.run(200);
  s.speaker.take([{ text: 'Before.', pause: 0 }, ...s.list], 2);
  s.run(20_000);
  assert.deepEqual(s.said, [TEXTS[1], TEXTS[2]]);
  assert.deepEqual(s.log.slice(-4), ['>3', 'heard 3', 'idle', 'ended']);
});

test('an old end that comes when the next sentence speaks', () => {
  for (const lateEnd of [30, 100, 900]) {
    const s = stage(TEXTS, { mode: { lateEnd } });
    s.speaker.play(s.list, 0);
    s.run(300);
    s.speaker.step(1);
    s.run(lateEnd + 100);
    assert.deepEqual(s.log.filter((l) => l.startsWith('heard')), [], String(lateEnd));
    assert.equal(s.speaker.index, 1);
    s.run(60_000);
    assert.deepEqual(s.said, TEXTS);
    assert.deepEqual(s.log.filter((l) => l.startsWith('heard')), ['heard 1', 'heard 2']);
  }
});

const LONG = 'This sentence has so many words that a voice needs more than six seconds until it has said the last of all.';

test('a voice that was cut off was not heard', () => {
  for (const words of [false, true]) {
    // After 2 of 13 seconds.
    const s = stage([LONG, TEXTS[1]], { mode: { cutAt: 2000, words } });
    s.has.ms = 120;
    s.speaker.play(s.list, 0);
    s.run(2100);
    s.has.mode = { words };
    s.run(2000);
    assert.deepEqual(s.said, [LONG, LONG]);
    assert.ok(!s.log.includes('heard 0'));
    s.run(60_000);
    assert.deepEqual(s.said, [LONG, LONG, TEXTS[1]]);
    assert.equal(s.log.at(-1), 'ended');
  }
  // Again and again at the same place: that is no quick voice either.
  const s = stage([LONG, LONG, LONG], { mode: { cutAt: 1500 } });
  s.speaker.play(s.list, 0);
  s.run(120_000);
  assert.ok(!s.log.some((l) => l.startsWith('heard')));
  assert.equal(s.log.at(-1), 'fault silent');
});

test('a very quick voice whose end gets lost', () => {
  const s = stage([LONG, TEXTS[1]], { mode: { noEnd: true } });
  s.has.ms = 28;
  s.speaker.play(s.list, 0);
  s.run(30_000);
  // The second time took as long, so it is the whole sentence.
  assert.deepEqual(s.said, [LONG, LONG, TEXTS[1]]);
  assert.equal(s.log.at(-1), 'ended');
});

test('a slow voice is not taken for a stuck one', () => {
  const digits = 'Call 0701234567 or 0707654321 or 0709999999 or 0708888888 now.';
  const word = 'x'.repeat(80);
  for (const [text, ms, rate, mode] of [
    [digits, 380, 1, {}],
    [digits, 380, 1, { words: true }],
    // The voice takes no more than twice the speed.
    [LONG, 120, 3, { topRate: 2 }],
    // Without words, one event for the sentence says nothing about how far it is.
    [LONG, 120, 1, { sentences: true }],
    // A long word has one event at its beginning.
    [word, 120, 1, { sentences: true }],
  ]) {
    const s = stage([text], { mode });
    s.has.ms = ms;
    s.speaker.setRate(rate);
    s.speaker.play(s.list, 0);
    s.run(120_000);
    assert.deepEqual(s.said, [text]);
    assert.deepEqual(s.log.slice(-3), ['heard 0', 'idle', 'ended']);
  }
});

test('the browser says "sentence", and that is no word', () => {
  const s = stage(TEXTS, { mode: { sentences: true } });
  s.has.logWords = true;
  s.speaker.play(s.list, 0);
  s.run(60_000);
  assert.ok(!s.log.some((l) => l.startsWith('w')));
});

test('a slow voice says a long sentence in parts', () => {
  const s = stage([LONG, TEXTS[1]], { mode: { words: true } });
  s.has.logWords = true;
  s.speaker.setRate(0.5);
  s.speaker.play(s.list, 0);
  s.run(120_000);
  const parts = s.said.slice(0, -1);
  assert.equal(parts.length, 2);
  assert.equal(parts.join(' '), LONG);
  // It is one sentence for the reader, and the words are where they are in it.
  assert.deepEqual(s.log.filter((l) => /^(>|heard)/.test(l)), ['>0', 'heard 0', '>1', 'heard 1']);
  assert.ok(s.log.includes(`w0:${LONG.indexOf(parts[1]) + 5}`));
  assert.ok(Math.abs(s.took[0] - LONG.length * 120) < 500);
  // A pause goes back to the beginning of the sentence, also from its second part.
  const again = stage([LONG]);
  again.speaker.setRate(0.5);
  again.speaker.play(again.list, 0);
  again.run(8000);
  assert.equal(again.said.length, 2);
  again.speaker.pause();
  again.speaker.resume();
  again.run(100);
  assert.equal(again.said.at(-1), parts[0]);
});

test('an end that comes too early, measured from the question', () => {
  // The browser says "start" late, and the end right after it.
  const quick = stage(['Yes.', TEXTS[1]], { mode: { dud: () => true, dudAfter: 60 } });
  quick.speaker.play(quick.list, 0);
  quick.run(5000);
  assert.ok(!quick.log.some((l) => l.startsWith('heard')), 'less than 80 ms is nothing');
  // Dots are no letters.
  const dots = stage([`Well${'.'.repeat(90)}`], { mode: { dud: () => true, dudAfter: 300 } });
  dots.speaker.play(dots.list, 0);
  dots.run(5000);
  assert.equal(dots.log.at(-1), 'ended');
});

test('it says when the user went to a sentence', () => {
  const s = stage([...TEXTS, 'Four of them.', 'Five of them.']);
  s.speaker.play(s.list, 0);
  s.run(1500);
  s.speaker.pause();
  s.speaker.resume();
  s.run(100);
  s.speaker.step(1);
  s.run(60_000);
  // The start, on by itself, the same after a pause, the step, and on by itself.
  assert.deepEqual(s.jumps, [0, -1, -1, 2, -1, -1]);
});
