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

export function anchorAt(text: string, from: number, to: number): Anchor {
  return {
    before: text.slice(Math.max(0, from - CONTEXT), from),
    quote: text.slice(from, to),
    after: text.slice(to, to + CONTEXT),
  };
}

/** Finds the words again. If they changed, the place between what was around them. Nothing if that changed too. */
export function locate(text: string, { before, quote, after }: Anchor): Position | undefined {
  let best: Position | undefined;
  let score = -1;
  for (let from = text.indexOf(quote); quote && from >= 0; from = text.indexOf(quote, from + 1)) {
    const to = from + quote.length;
    const near = sameEnd(text.slice(Math.max(0, from - CONTEXT), from), before) + sameStart(text.slice(to, to + CONTEXT), after);
    if (near > score) [best, score] = [{ from, to, found: true }, near];
  }
  const start = only(text, before);
  const end = only(text, after);
  const from = start === undefined ? end : start + before.length;
  // The same words elsewhere, with other text around them, are not the ones of the comment.
  if (best && (from === undefined || score * 3 >= before.length + after.length)) return best;
  if (from === undefined) return undefined;
  const to = end !== undefined && end >= from && end - from <= LONGEST ? end : from;
  return { from, to, found: false };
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
