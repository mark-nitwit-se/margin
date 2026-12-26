/**
 * Guesses the language of an article that does not say it, for the choice of the voice. It counts short words that are frequent in
 * one language, and looks at the letters where those are enough. A wrong guess costs only a voice that does not fit.
 */

/** Danish and Norwegian have only the words that the other does not have, because they share most of them. */
const WORDS: Record<string, string> = {
  en: 'the and of to is that it for was with as are this from have not they but which you his her were has',
  sv: 'och att det som är inte på av för med den till ett jag har de om var från när vi kan men eller också',
  da: 'af hvad nogle blev efter mig sig ud op meget deres hvor kun hvis også være jeg ikke mod lige siden kunne',
  no: 'av hva noen ble etter meg seg ut opp mye deres hvor bare hvis også være jeg ikke mot fra kunne',
  de: 'der die und das ist nicht ein eine den von zu mit sich auf für dem auch wird sind als wie ich oder',
  nl: 'de het een van en dat niet is zijn op te met voor aan er maar om ook als naar bij wordt deze',
  fr: 'le la les des et est une dans que qui pour pas sur du au avec ce il elle sont plus par nous mais',
  es: 'el la los las de que y en un una es por con para no se del al como más pero su fue',
  pt: 'o os as de que e em um uma é por com para não se do da no na como mais mas foi são',
  it: 'il di che è la un una per non con sono del della le si da come più anche ma nel gli questo',
  pl: 'i w nie na się że z do to jest jak ale o od po co przez tak był dla tym które są',
  fi: 'ja on ei että se oli hän mutta kun ovat myös kuin tai niin sen joka mitä ole hänen voi',
};
const LISTS = Object.entries(WORDS).map(([lang, words]) => ({ lang, words: new Set(words.split(' ')) }));

/** Letters that belong to one language, or to one that is by far the most frequent. The order counts: Japanese has Chinese letters too. */
const LETTERS: [string, RegExp][] = [
  ['ja', /[\u3040-\u30ff]/g],
  ['ko', /[\uac00-\ud7af]/g],
  ['zh', /[\u3400-\u9fff]/g],
  ['ar', /[\u0600-\u06ff]/g],
  ['he', /[\u0590-\u05ff]/g],
  ['el', /[\u0370-\u03ff]/g],
  ['th', /[\u0e00-\u0e7f]/g],
  ['hi', /[\u0900-\u097f]/g],
  // The letters that Russian does not have.
  ['uk', /[іїєґ]/gi],
  ['ru', /[\u0400-\u04ff]/g],
];
/** This part of all letters is more than a quote or a name. */
const PART: Record<string, number> = { ja: 0.1, uk: 0.03 };

/** More than this says nothing new. */
const ENOUGH = 20_000;

/** The language of a text, such as `en`, or null if it is too short or not clear. */
export function guessLanguage(text: string): string | null {
  text = text.slice(0, ENOUGH);
  const letters = text.match(/\p{L}/gu)?.length ?? 0;
  if (!letters) return null;
  for (const [lang, own] of LETTERS) if ((text.match(own)?.length ?? 0) / letters > (PART[lang] ?? 0.4)) return lang;

  const words = text.toLowerCase().match(/\p{L}+/gu)!;
  const counts = LISTS.map(({ lang, words: known }) => ({ lang, hits: words.filter((w) => known.has(w)).length })).sort((a, b) => b.hits - a.hits);
  const [first, second] = counts;
  return first.hits >= 4 && first.hits >= words.length * 0.08 && first.hits >= second.hits * 1.2 ? first.lang : null;
}
