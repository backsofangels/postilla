/** Which parts of a LaTeX source are not prose. */

export interface Range {
  from: number;
  to: number;
  /** What is inside is not LaTeX to follow: a comment, code, math, a definition, the preamble. */
  raw: boolean;
}

/** Environments with no prose at all. */
const RAW = /^(?:verbatim|Verbatim|lstlisting|minted|comment|filecontents|tikzpicture|thebibliography)\*?$/;
/** Math cannot go past the paragraph, so one still being typed hides no more than that. */
const MATH = /^(?:equation|align|alignat|flalign|gather|multline|eqnarray|math|displaymath)\*?$/;
/** Braced arguments that follow `\begin{...}` and are not text. */
const BEGIN_ARGUMENTS: Record<string, number> = {
  tabular: 1, "tabular*": 2, tabularx: 2, longtable: 1, array: 1, minipage: 1, column: 1, multicols: 1, subfigure: 1,
};
const DEFINITION = /^(?:(?:re)?newcommand|providecommand|(?:re)?newenvironment|newtheorem|DeclareMathOperator|(?:New|Renew|Provide|Declare)DocumentCommand|def)$/;
/** Braced arguments that are not text. */
const ARGUMENTS: Record<string, number> = {
  label: 1, input: 1, include: 1, includeonly: 1, subfile: 1, includegraphics: 1, bibliography: 1,
  bibliographystyle: 1, addbibresource: 1, usepackage: 1, RequirePackage: 1, documentclass: 1,
  graphicspath: 1, pagestyle: 1, thispagestyle: 1, pagenumbering: 1, vspace: 1, hspace: 1, color: 1,
  textcolor: 1, texorpdfstring: 1, colorbox: 1, usetikzlibrary: 1, hypersetup: 1, lstset: 1, geometry: 1,
  setlength: 2, setcounter: 2, addtocounter: 2,
};

function sticky(pattern: RegExp, text: string, at: number) {
  pattern.lastIndex = at;
  return pattern.exec(text);
}

function search(pattern: RegExp, text: string, from: number) {
  return sticky(pattern, text, from)?.index ?? text.length;
}

/** Keeps the last answer, so that many questions about one long line or paragraph read it once. */
function cached(pattern: RegExp) {
  let last = "";
  let start = 0;
  let end = -1;
  return (text: string, from: number) => {
    if (text !== last || from < start || from > end) {
      [last, start, end] = [text, from, search(pattern, text, from)];
    }
    // An equal string of another origin would be compared character by character every time.
    last = text;
    return end;
  };
}

const lineEnd = cached(/[\r\n]/g);
const paragraphEnd = cached(/\n[ \t\r]*\n/g);

/** Far more than any real address, delimited code or \def takes. */
const MAX = 5000;

/** `indexOf` that gives up after `MAX` characters. */
function near(text: string, sign: string, from: number) {
  const index = text.slice(from, from + MAX).indexOf(sign);
  return index < 0 ? -1 : from + index;
}

/** Past the spaces, one line ending at most, and the comment before it. */
export function after(text: string, at: number): number {
  return at + sticky(/[ \t]*(?:(?:%[^\r\n]*)?\r?\n[ \t]*)?/y, text, at)![0].length;
}

/** The bit of each closing sign in what `find` has already walked. */
const WALKED: Record<string, number> = { $: 1, $$: 2, "\\]": 4, "\\)": 8 };

/**
 * Where the math that `close` ends does, or -1. A search depends only on where it is, and a
 * successful one is never walked again: meeting `walked` means failing the same way, so all is read once.
 */
function find(text: string, from: number, close: string, limit: number, walked: Uint8Array): number {
  const bit = WALKED[close];
  for (let i = from; i < limit; i++) {
    if (text.startsWith(close, i)) return i + close.length;
    if (walked[i] & bit) return -1;
    walked[i] |= bit;
    if (text[i] === "\\") i++;
    else if (text[i] === "%") i = lineEnd(text, i) - 1;
  }
  return -1;
}

/** What is known of the groups of the last text: where each ends, or `-limit - 1` if not before `limit`. */
let known = { text: "", ends: new Map<number, number>() };

/** Records every group met on the way, so that no opener is read twice. */
function scan(text: string, at: number, limit: number) {
  const { ends } = known;
  // For each brace depth, its `{` and the `[` still waiting for their `]`.
  const levels = [text[at] === "{" ? { brace: at, brackets: [] as number[] } : { brace: -1, brackets: [at] }];
  for (let i = at + 1; i < limit; i++) {
    const sign = text[i];
    if (sign === "\\") i++;
    else if (sign === "%") i = lineEnd(text, i) - 1;
    else if (sign === "{") levels.push({ brace: i, brackets: [] });
    else if (sign === "[") levels[levels.length - 1].brackets.push(i);
    else if (sign === "]") {
      for (const open of levels[levels.length - 1].brackets.splice(0)) ends.set(open, i + 1);
      if (text[at] === "[" && ends.get(at) === i + 1) return;
    } else if (sign === "}") {
      const { brace, brackets } = levels.pop()!;
      for (const open of brackets) ends.set(open, -Infinity);
      if (brace >= 0) ends.set(brace, i + 1);
      if (!levels.length) return;
    }
  }
  for (const { brace, brackets } of levels) {
    for (const open of brace >= 0 ? [brace, ...brackets] : brackets) ends.set(open, -limit - 1);
  }
}

/** Where the `{}` or `[]` group that opens at `at` ends, or -1. */
export function group(text: string, at: number, limit = paragraphEnd(text, at)): number {
  if (known.text !== text) known = { text, ends: new Map() };
  else known.text = text;
  const before = known.ends.get(at);
  if (before === undefined || (before < 0 && -before - 1 < limit)) scan(text, at, limit);
  const end = known.ends.get(at)!;
  return end >= 0 && end <= limit ? end : -1;
}

/** `[...]` groups on the same line. */
function options(text: string, at: number): number {
  for (;;) {
    const open = at + sticky(/[ \t]*/y, text, at)![0].length;
    const end = text[open] === "[" ? group(text, open) : -1;
    if (end < 0) return at;
    at = end;
  }
}

/** `|code|`, with any character as the delimiter. */
function delimited(text: string, at: number): number {
  const end = near(text, text[at], at + 1);
  return end < 0 || end >= lineEnd(text, at) ? at : end + 1;
}

/** Sorted ranges that do not overlap. */
export function skipped(text: string): Range[] {
  const found: Range[] = [];
  let hasClass = false;
  let began = false;
  const walked = new Uint8Array(text.length);
  const add = (from: number, to: number, raw: boolean) => {
    found.push({ from, to, raw });
    return to;
  };

  /** The end of what the command at `from` takes away, which is where to go on. */
  function command(from: number): number {
    const match = sticky(/\\([a-zA-Z@]+)\*?/y, text, from);
    if (!match) {
      const next = text[from + 1] ?? "";
      if ((next === "[" || next === "(") ) {
        const close = next === "[" ? "\\]" : "\\)";
        const end = find(text, from + 2, close, paragraphEnd(text, from), walked);
        if (end >= 0) return add(from, end, true);
      }
      // An accent stays in its word.
      if (/^[`'^"~=.-]$/.test(next)) return from + 2;
      return add(from, next === "\\" ? options(text, from + 2) : Math.min(from + 2, text.length), false);
    }
    const [whole, name] = match;
    let at = from + whole.length;
    if (/^[cvuHkr]$/.test(name) && text[at] === "{") return at;

    if (name === "begin" || name === "end") {
      const argument = sticky(/[ \t]*\{([^{}\r\n]*)\}/y, text, at);
      if (!argument) return add(from, at, false);
      const environment = argument[1];
      at += argument[0].length;
      if (name === "begin" && (RAW.test(environment) || MATH.test(environment))) {
        const close = `\\end{${environment}}`;
        const limit = MATH.test(environment) ? paragraphEnd(text, at) : text.length;
        // Either way all that is read here is skipped, so nothing is read twice.
        const end = text.slice(at, limit + close.length).indexOf(close);
        return add(from, end < 0 || at + end >= limit ? limit : at + end + close.length, true);
      }
      if (environment === "document" && hasClass) {
        if (name === "end") return add(from, text.length, true);
        if (!began) {
          began = true;
          found.length = 0;
          return add(0, at, true);
        }
      }
      if (name === "begin") {
        at = options(text, at);
        for (let n = BEGIN_ARGUMENTS[environment] ?? 0; n > 0; n--) {
          const open = after(text, at);
          const end = text[open] === "{" ? group(text, open) : -1;
          if (end < 0) break;
          at = options(text, end);
        }
      }
      return add(from, at, false);
    }

    if (name === "verb") return add(from, delimited(text, at), true);
    if (name === "lstinline" || name === "mintinline") {
      at = options(text, at);
      if (name === "mintinline" && text[at] === "{") at = Math.max(at, group(text, at));
      return add(from, text[at] === "{" ? Math.max(at, group(text, at)) : delimited(text, at), true);
    }
    if (name === "tikz") {
      at = after(text, options(text, at));
      const end = text[at] === "{" ? group(text, at) : near(text, ";", at) + 1;
      return add(from, end > at ? end : at, true);
    }
    if (name === "url" || name === "path" || name === "href") {
      // A % is part of an address, not a comment.
      at = options(text, at);
      if (text[at] !== "{") return add(from, delimited(text, at), false);
      const end = near(text, "}", at);
      return add(from, end < 0 || end >= lineEnd(text, at) ? at : end + 1, false);
    }
    if (DEFINITION.test(name)) {
      if (name === "def") at += sticky(/[^{\r\n]{0,5000}/y, text, at)![0].length;
      else {
        const bare = sticky(/[ \t]*\\[a-zA-Z@]+/y, text, at);
        if (bare) at += bare[0].length;
      }
      for (;;) {
        const open = after(text, at);
        const end = text[open] === "{" || text[open] === "[" ? group(text, open, text.length) : -1;
        if (end < 0) return add(from, at, true);
        at = end;
      }
    }

    if (name === "documentclass") hasClass = true;
    at = options(text, at);
    let count = /cite/i.test(name) ? (/cites$/i.test(name) ? Infinity : 1) : /ref$/.test(name) && name !== "hyperref" ? 1 : /refrange$/.test(name) ? 2 : (ARGUMENTS[name] ?? 0);
    for (; count > 0; count--) {
      let open = after(text, at);
      while (text[open] === "[" && group(text, open) >= 0) open = after(text, group(text, open));
      const end = text[open] === "{" ? group(text, open) : -1;
      if (end < 0) break;
      at = end;
    }
    return add(from, at, false);
  }

  const next = /[%$\\]/g;
  for (let i = 0; i < text.length; ) {
    i = search(next, text, i);
    if (i >= text.length) break;
    if (text[i] === "%") i = add(i, lineEnd(text, i), true);
    else if (text[i] === "$") {
      const sign = text[i + 1] === "$" ? "$$" : "$";
      const end = find(text, i + sign.length, sign, paragraphEnd(text, i), walked);
      i = end < 0 ? i + sign.length : add(i, end, true);
    } else i = command(i);
  }
  return hasClass && !began ? [{ from: 0, to: text.length, raw: true }] : found;
}

export function countWords(text: string, ranges = skipped(text)): number {
  let prose = "";
  let last = 0;
  for (const { from, to } of ranges) {
    prose += `${text.slice(last, from)} `;
    last = to;
  }
  prose += text.slice(last);
  return prose
    .replace(/\\[`'^"~=.-]|\\[cvuHkr](?=\{)|[{}]/g, "")
    .split(/[\s~&]+|-{2,}|[–—]/)
    .filter((word) => /[\p{L}\p{N}]/u.test(word)).length;
}

/** True where `$…$` is needed: false inside math, comments, code, the preamble, and whenever in doubt. */
export function plainMath(text: string, at: number): boolean {
  // The probe tells apart what only touches the cursor from what goes on past it.
  const ranges = skipped(`${text.slice(0, at)}1${text.slice(at)}`);
  if (ranges.some(({ from, to }) => from <= at && at < to)) return false;
  // Math still open has no range: look for its opener in the paragraph before the cursor.
  const before = text.slice(0, at);
  const breaks = [...before.matchAll(/\n[ \t\r]*\n/g)];
  const paragraph = breaks[breaks.length - 1];
  const start = paragraph ? paragraph.index + paragraph[0].length : 0;
  let last = start;
  for (const { from, to } of ranges) {
    if (to <= start || from >= at) continue;
    if (text.slice(last, from).includes("$") || /^\\[([]$/.test(text.slice(from, to))) return false;
    last = to;
  }
  return !text.slice(last, at).includes("$");
}
