/**
 * The `% !TEX` comments that other LaTeX editors use too, read with the same rules as Rust.
 * Texts are the ones of CodeMirror, with lines divided by `\n`: a `\r` at the end of a line stays.
 */
export type Engine = "pdflatex" | "xelatex" | "lualatex";

export interface Change {
  from: number;
  to: number;
  insert: string;
}

const PROGRAM = /^\s*%\s*!tex\s*(?:ts-)?program\s*=(.*)$/i;
const ROOT = /^\s*%\s*!tex\s*root\s*=/i;
const TEX = /^\s*%\s*!tex/i;
const HEAD = 20;

/** The lines among the first 20 that are this comment, without the BOM. */
function find(text: string, comment: RegExp) {
  const found: { from: number; to: number; line: string }[] = [];
  let from = text.startsWith("\uFEFF") ? 1 : 0;
  for (const whole of text.slice(from).split("\n").slice(0, HEAD)) {
    const line = whole.replace(/\r$/, "");
    if (comment.test(line)) found.push({ from, to: from + line.length, line });
    from += whole.length + 1;
  }
  return found;
}

export function engineOf(text: string): Engine {
  const [found] = find(text, PROGRAM);
  const value = found && PROGRAM.exec(found.line)![1].trim().toLowerCase();
  return value === "xelatex" || value === "lualatex" ? value : "pdflatex";
}

/** Takes a whole line away, with its ending. */
function remove(text: string, { from, to }: { from: number; to: number }): Change {
  if (text[to] === "\r") to++;
  if (text[to] === "\n") to++;
  else if (text[from - 1] === "\n") from--;
  return { from, to, insert: "" };
}

/**
 * Writes `line` over the first such comment, or as the first line, after a `%&format` one.
 * A `!TEX` comment that the new line would push out of the first 20 moves up with it.
 */
function set(text: string, comment: RegExp, line: string, shorter = false): Change[] {
  const [found] = find(text, comment);
  if (found) return [{ from: found.from, to: found.to, insert: line }];
  let start = text.startsWith("\uFEFF") ? 1 : 0;
  const end = /^[^\n]*\r\n/.test(text) ? "\r\n" : "\n";
  let before = "";
  if (text.startsWith("%&", start)) {
    const next = text.indexOf("\n", start) + 1;
    if (!next) before = end;
    start = next || text.length;
  }
  // `shorter`: a line above goes away in the same change, so nothing is pushed.
  const last = shorter ? undefined : find(text, TEX).find((other) => text.slice(0, other.from).split("\n").length === HEAD);
  const moved = last ? last.line + end : "";
  const insert = { from: start, to: start, insert: before + line + end + moved };
  return last ? [insert, remove(text, last)] : [insert];
}

/** With `withoutRoot` the file also stops naming another one, in the same change. */
export function programChanges(text: string, engine: Engine, withoutRoot = false): Change[] {
  const removed = withoutRoot ? rootChanges(text, null) : [];
  return [...removed, ...set(text, PROGRAM, `% !TEX program = ${engine}`, removed.length > 0)];
}

/** `path` is relative to the folder of the file. Without it, the file stops naming another one. */
export function rootChanges(text: string, path: string | null): Change[] {
  if (path !== null) return set(text, ROOT, `% !TEX root = ${path}`);
  // All of them, otherwise the next one would take the place of the first.
  return find(text, ROOT).map((found) => remove(text, found));
}
