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

/** The document as LaTeX reads it from `main`, following the files it includes. */
export async function outline(main: string, files: string[], read: (path: string) => Promise<string>): Promise<Outline> {
  const headings: Heading[] = [];
  const unread = new Set<string>();
  const open = new Set<string>();
  const folder = main.slice(0, Math.max(0, main.lastIndexOf("/")));
  const names = new Map(files.map((path) => [fromFolder(folder, path), path]));
  let words = 0;
  let visited = 0;

  async function visit(path: string) {
    if (open.has(path) || visited >= MAX_FILES) return;
    visited++;
    let text: string;
    try {
      text = await read(path);
    } catch {
      unread.add(path);
      return;
    }
    open.add(path);
    const ranges = skipped(text);
    words += countWords(text, ranges);
    const raw = ranges.filter((range) => range.raw);
    let next = 0;
    let line = 1;
    let counted = 0;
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
        if (!name) continue;
        const target = names.get(`${name}.tex`) ?? names.get(name);
        if (target) await visit(target);
        else unread.add(name);
        continue;
      }
      if (text[at] === "[" && group(text, at) >= 0) at = after(text, group(text, at));
      const end = text[at] === "{" ? group(text, at) : -1;
      if (end < 0) continue;
      for (; counted < from; counted++) if (text[counted] === "\n") line++;
      headings.push({ level, title: plain(text.slice(at + 1, end - 1)), path, line });
    }
    open.delete(path);
  }

  await visit(main);
  return { headings, words, unread: [...unread] };
}
