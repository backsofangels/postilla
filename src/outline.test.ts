import { expect, test } from "vitest";
import { outline } from "./outline";

const run = async (files: Record<string, string>, main = "main.tex") =>
  (await outline(main, Object.keys(files), async (path) => files[path]))!;

test("follows the chapters in order, with CRLF lines", async () => {
  const result = await run({
    "doc/main.tex":
      "\\documentclass{book}\r\n\\input{glyphtounicode}\r\n\\begin{document}\r\n\\chapter{Uno}\r\n\\include{cap/due}\r\n\\section*{Tre \\emph{e {mezzo}}}\r\n\\input{./cap/due.tex}\r\n\\end{document}",
    "doc/cap/due.tex": "testo\r\n\r\n\\section[b]{Due \\LaTeX{}\\label{x}}",
  }, "doc/main.tex");
  expect(result.headings.map((h) => [h.level, h.title, h.path, h.line])).toEqual([
    [1, "Uno", "doc/main.tex", 4],
    [2, "Due LaTeX", "doc/cap/due.tex", 3],
    [2, "Tre e mezzo", "doc/main.tex", 6],
    [2, "Due LaTeX", "doc/cap/due.tex", 3],
  ]);
  expect(result.unread).toEqual([]);
});

test("an open equation hides no section, titles read well", async () => {
  const result = await run({ "main.tex": "\\begin{equation} x\n\n\\section{\\texorpdfstring{$\\alpha$}{alpha} \\LaTeX\\ qui}" });
  expect(result.headings.map((h) => h.title)).toEqual(["alpha LaTeX qui"]);
});

test("stops on cycles, reports missing files, ignores comments and code", async () => {
  const result = await run({
    "main.tex": "% \\section{no}\n\\begin{verbatim}\n\\section{no}\n\\end{verbatim}\n\\newcommand{\\x}{\\section{no}}\n\\input{a}\\input{manca}\\input{}",
    "a.tex": "\\section{si}\\input{main}",
  });
  expect(result.headings.map((h) => h.title)).toEqual(["si"]);
  expect(result.unread).toEqual(["manca"]);
  expect(result.words).toBe(1);
});

test("reads each file once, and no more when stale", async () => {
  const files: Record<string, string> = { "main.tex": "\\input{a}\\input{a}", "a.tex": "\\section{si}" };
  const reads: string[] = [];
  const read = async (path: string) => {
    reads.push(path);
    return files[path];
  };
  expect((await outline("main.tex", Object.keys(files), read))!.headings).toHaveLength(2);
  expect(reads).toEqual(["main.tex", "a.tex"]);
  expect(await outline("main.tex", Object.keys(files), read, () => reads.length > 2)).toBeUndefined();
  expect(reads).toHaveLength(3);
});
