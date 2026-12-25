/** The words a comment is about, with some of the text around them. */
export interface Anchor {
  before: string;
  quote: string;
  after: string;
}

export interface Position {
  from: number;
  to: number;
  /** The quoted words are still there. */
  found: boolean;
}

const CONTEXT = 60;
/** Less than this can be anywhere. */
const ENOUGH = 12;
const LONGEST = 5000;
/** A word found more times than this is not worth comparing one by one. */
const OCCURRENCES = 1000;
/** Given by `places` after the last one it looks at, when there are more. */
const CUT = -1;
/** Longer words are searched by their start: `indexOf` with a long one can be quadratic. */
const HEAD = 60;

export function anchorAt(text: string, from: number, to: number): Anchor {
  return {
    before: text.slice(Math.max(0, from - CONTEXT), from),
    quote: text.slice(from, to),
    after: text.slice(to, to + CONTEXT),
  };
}

/**
 * Finds the words again. If they changed, the place between what was around them. Nothing if that changed too,
 * or if `until`, a time of `performance.now()`, has passed.
 */
export function locate(text: string, anchor: Anchor, until = Infinity): Position | undefined {
  if (performance.now() >= until) return undefined;
  const { quote } = anchor;
  // Other programs write comments too: longer context than ours is not compared.
  const before = anchor.before.slice(-CONTEXT);
  const after = anchor.after.slice(0, CONTEXT);
  // Unchanged surroundings are found at once, however common the words are.
  const whole = quote && (before || after) ? places(text, before + quote + after, until).next().value : undefined;
  if (whole !== undefined && whole !== CUT) return { from: whole + before.length, to: whole + before.length + quote.length, found: true };
  let best: Position | undefined;
  let score = -1;
  for (const from of places(text, quote, until)) {
    // Also a search cut short.
    if (from === CUT) return undefined;
    const to = from + quote.length;
    const near = sameEnd(text.slice(Math.max(0, from - CONTEXT), from), before) + sameStart(text.slice(to, to + CONTEXT), after);
    if (near > score) [best, score] = [{ from, to, found: true }, near];
  }
  // A search cut short could point at the wrong words.
  if (performance.now() >= until) return undefined;
  const start = only(text, before);
  const end = only(text, after);
  const from = start === undefined ? end : start + before.length;
  // The same words elsewhere, with other text around them, are not the ones of the comment.
  if (best && (from === undefined || score * 3 >= before.length + after.length)) return best;
  if (from === undefined) return undefined;
  const to = end !== undefined && end >= from && end - from <= LONGEST ? end : from;
  return { from, to, found: false };
}

/** Where the words are, among the first places where they start. */
function* places(text: string, words: string, until: number) {
  const head = words.slice(0, HEAD);
  let left = OCCURRENCES;
  for (let at = text.indexOf(head); words && at >= 0 && performance.now() < until; at = text.indexOf(head, at + 1)) {
    if (left-- === 0) {
      yield CUT;
      return;
    }
    if (text.startsWith(words, at)) yield at;
  }
}

/** Where the words are, if they are in one place only. */
function only(text: string, words: string) {
  if (words.trim().length < ENOUGH) return undefined;
  const index = text.indexOf(words);
  return index >= 0 && text.indexOf(words, index + 1) < 0 ? index : undefined;
}

function sameStart(a: string, b: string) {
  let length = 0;
  while (length < a.length && length < b.length && a[length] === b[length]) length++;
  return length;
}

function sameEnd(a: string, b: string) {
  let length = 0;
  while (length < a.length && length < b.length && a[a.length - 1 - length] === b[b.length - 1 - length]) length++;
  return length;
}
