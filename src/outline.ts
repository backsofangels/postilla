import { fromFolder } from "./complete";
import { after, countWords, group, skipped } from "./prose";

export interface Heading {
  level: number;
  /** Empty when there is nothing readable in it. */
  title: string;
  path: string;
  line: number;
}

export interface Outline {
  headings: Heading[];
  words: number;
  /** Included files that are not in the project or cannot be read. */
  unread: string[];
}

const LEVELS = ["part", "chapter", "section", "subsection", "subsubsection"];
const COMMAND = /\\(part|chapter|section|subsection|subsubsection|input|include|subfile)(?![a-zA-Z@])\*?/g;
const MAX_FILES = 1000;
/** shortcut: past these the outline is cut short, raise them if real projects get there. */
const MAX_CHARACTERS = 20_000_000;
const MAX_HEADINGS = 2000;
const MAX_UNREAD = 50;
const MAX_TITLE = 500;

/** What one file adds, in order: its own headings and the names it includes. */
interface Scan {
  words: number;
  length: number;
  items: (Heading | string)[];
}

/** shortcut: accents written as commands lose their mark in titles. */
function plain(title: string) {
  return title
    .replace(/(?<!\\)%.*/g, "")
    .replace(/\\(?:label|index|footnote|texorpdfstring)\s*\{(?:[^{}]|\{[^{}]*\})*\}/g, "")
    // A name before an argument goes away, one alone like \LaTeX or \alpha is the text.
    .replace(/\\([a-zA-Z]+)\*?(\{(?!\}))?|\\([%&$#_])|\\\\|\\.|[{}$]|~/g, (match, name, argument, symbol) =>
      name ? (argument ? "" : name) : (symbol ?? (/^(?:~|\\[\\ ])$/.test(match) ? " " : "")),
    )
    .replace(/\s+/g, " ")
    .trim();
}

function scan(path: string, text: string): Scan {
  const items: Scan["items"] = [];
  const ranges = skipped(text);
  const raw = ranges.filter((range) => range.raw);
  let next = 0;
  let line = 1;
  let counted = 0;
  let headings = 0;
  for (const match of text.matchAll(COMMAND)) {
    const from = match.index;
    while (next < raw.length && raw[next].to <= from) next++;
    if (next < raw.length && raw[next].from <= from) continue;
    // After an odd number of backslashes this one ends a line break.
    let before = from;
    while (text[before - 1] === "\\") before--;
    if ((from - before) % 2) continue;

    let at = after(text, from + match[0].length);
    const level = LEVELS.indexOf(match[1]);
    if (level < 0) {
      if (text[at] !== "{") continue;
      const end = group(text, at);
      const name = end < 0 ? "" : text.slice(at + 1, end - 1).trim().replace(/^\.\//, "");
      if (name) items.push(name);
      continue;
    }
    if (headings >= MAX_HEADINGS) continue;
    if (text[at] === "[" && group(text, at) >= 0) at = after(text, group(text, at));
    const end = text[at] === "{" ? group(text, at) : -1;
    if (end < 0) continue;
    for (; counted < from; counted++) if (text[counted] === "\n") line++;
    headings++;
    items.push({ level, title: plain(text.slice(at + 1, Math.min(end - 1, at + 1 + MAX_TITLE))), path, line });
  }
  return { words: countWords(text, ranges), length: text.length, items };
}

/** The document as LaTeX reads it from `main`, following the files it includes. Nothing if `stale` says so. */
export async function outline(
  main: string,
  files: string[],
  read: (path: string) => Promise<string>,
  stale: () => boolean = () => false,
): Promise<Outline | undefined> {
  const headings: Heading[] = [];
  const unread = new Set<string>();
  const open = new Set<string>();
  const scans = new Map<string, Scan | undefined>();
  const folder = main.slice(0, Math.max(0, main.lastIndexOf("/")));
  const names = new Map(files.map((path) => [fromFolder(folder, path), path]));
  let words = 0;
  let visited = 0;
  let characters = 0;
  let stopped = false;

  const missing = (name: string) => {
    if (unread.size < MAX_UNREAD) unread.add(name.slice(0, 200));
  };

  async function visit(path: string) {
    if (stopped || open.has(path) || visited >= MAX_FILES) return;
    visited++;
    if (!scans.has(path)) {
      if ((stopped = stale())) return;
      const text = characters < MAX_CHARACTERS ? await read(path).catch(() => undefined) : undefined;
      scans.set(path, text === undefined || characters + text.length > MAX_CHARACTERS ? undefined : scan(path, text));
    }
    const file = scans.get(path);
    // A file included many times counts each time, up to the same total.
    if (!file || characters + file.length > MAX_CHARACTERS) return missing(path);
    characters += file.length;
    words += file.words;
    open.add(path);
    for (const item of file.items) {
      if (typeof item !== "string") {
        if (headings.length < MAX_HEADINGS) headings.push(item);
        continue;
      }
      const target = names.get(`${item}.tex`) ?? names.get(item);
      if (target) await visit(target);
      else missing(item);
    }
    open.delete(path);
  }

  await visit(main);
  return stopped ? undefined : { headings, words, unread: [...unread] };
}
