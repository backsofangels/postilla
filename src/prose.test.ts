import { expect, test } from "vitest";
import { countWords, plainMath, skipped } from "./prose";
import { unchecked } from "./spelling";

const left = (text: string) => {
  let result = "";
  let last = 0;
  for (const { from, to } of skipped(text)) {
    expect(from).toBeGreaterThanOrEqual(last);
    result += text.slice(last, from);
    last = to;
  }
  return result + text.slice(last);
};

test.each([
  ["50\\% di casi", 3],
  ["uno % due tre\nquattro", 2],
  ["a\\\\% nascosto\nb", 2],
  ["prima \\begin{equation}\n x = y \n\\end{equation} dopo", 2],
  ["costa $ tanto\n\naltro testo $x$", 4],
  ["vedi \\autocite[p. 3]{x} e \\ref{sec:a}", 2],
  ["\\documentclass{article}\n\\title{No}\n\\begin{document}\ndell'articolo\n\\end{document}\nno", 1],
  ["perch\\'e citt\\`a \\emph{in}credibile", 3],
  ["\\section{Due parole}\\footnote{nota} \\caption{fine}", 4],
  ["\\href{http://a.it/%20}{qui} \\url{http://b.it} \\verb|no no| $$a$$ \\[ b \\]", 1],
  ["\\newcommand{\\x}[1]{no no} \\begin{tabular}{lcc} si \\end{tabular}", 1],
  ["\\begin{verbatim}\nno\n\\end{verbatim}\n\\begin{tikzpicture}no\\end{tikzpicture}\\begin{thebibliography}{9} no \\end{thebibliography}", 0],
  ["\\begin{equation} x\n\naltro testo", 2],
  ["\\RenewDocumentCommand{\\x}{}{no} \\texorpdfstring{$a$}{a} si", 2],
])("counts the words of %j", (text, words) => {
  expect(countWords(text)).toBe(words);
});

test("keeps the text of commands and skips their names", () => {
  expect(left("\\section[breve]{Lungo} \\textcolor{red}{si}")).toBe("{Lungo} {si}");
});

test("clips the ranges to what is on screen", () => {
  expect(unchecked(skipped("ab % cd\nef"), [{ from: 0, to: 5 }, { from: 8, to: 10 }])).toEqual([{ from: 3, to: 5 }]);
});

test.each(["$a$ ", "\\cite{", "\\[", "\\begin{math}", "\\(", "\\cite[", "\\url{", "\\verb|", "\\newcommand{", "\\def", "$$x$ ", "\\begin{math}\n\n", "\\url{%}$", "\\url{%}\\[", "\\url{%}$\n", "\\url{%}\\[\n", "\\url{%}$$\n", "\\url{%}\\(\n", "\\verb\\a\\$", "\\verb\\a\\\\["])(
  "reads 1 MB of %j in linear time",
  (piece) => {
    const text = piece.repeat(Math.ceil(1_000_000 / piece.length));
    const start = performance.now();
    skipped(text);
    // The editor and the outline each have their own string of the same file.
    skipped(` ${text}`.slice(1));
    expect(performance.now() - start).toBeLessThan(2000);
  },
);

test("closes long groups and keeps brackets inside braces apart", () => {
  const long = "a ".repeat(5000);
  expect(countWords(`\\newcommand{\\x}{${long}} si`)).toBe(1);
  expect(left("\\x[{]}] \\y[[z] fine")).toBe("  fine");
});

test("plainMath stands a great many paragraphs", () => {
  const text = "a\n\n".repeat(300_000);
  expect(plainMath(text, text.length)).toBe(true);
});

test("a failed search does not hide the math that closes later", () => {
  expect(left("$a \\url{%}$ b $ c")).toBe("$a  c");
});
