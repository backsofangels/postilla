import { expect, test } from "vitest";
import { findProblems } from "./problems";

const summary = (log: string) => findProblems(log).map((p) => [p.key, p.name, p.file, p.line]);

test("names the unknown command and hides the echoes of one mistake", () => {
  const log = `
e1.tex:6: Undefined control sequence.
l.6 ...ti di sensori sono comuni \\comandoinventato
                                                   \\cite{rossi2025}.
The control sequence at the end of the top line

LaTeX Warning: Citation \`rossi2025' on page 1 undefined on input line 6.

e1.tex:10: LaTeX Error: \\begin{tabular} on input line 9 ended by \\end{document}.
l.10 \\end{document}
e1.tex:10: Missing } inserted.
e1.tex:10: Missing \\cr inserted.
e1.tex:10: Emergency stop.
e1.tex:10:  ==> Fatal error occurred, no output PDF file produced!`;
  expect(summary(log)).toEqual([
    ["tex.undefinedCommand", "\\comandoinventato", "e1.tex", 6],
    ["tex.notClosed", "tabular", "e1.tex", 9],
  ]);
});

test("warns about missing citations and references once each, when nothing else is wrong", () => {
  const citation = "LaTeX Warning: Citation `rossi2025' on page 1 undefined on input line 6.";
  const log = `${citation}\n${citation}\nLaTeX Warning: Reference \`sec:x' on page 2 undefined on input line 9.`;
  expect(summary(log)).toEqual([
    ["tex.citation", "rossi2025", "", 6],
    ["tex.reference", "sec:x", "", 9],
  ]);
});

test("reads the messages of Tectonic, whose file names have no extension", () => {
  const log = `capitoli/cap:3: Undefined control sequence
something bad happened inside XeTeX; its output follows:
e2.tex:3: ! LaTeX Error: File \`inventato.sty' not found.
 (cap
! Undefined control sequence.
l.3 qui \\sbagliato
                  `;
  expect(summary(log)).toEqual([
    ["tex.undefinedCommand", "\\sbagliato", "capitoli/cap.tex", 3],
    ["tex.packageMissing", "inventato.sty", "e2.tex", 3],
  ]);
});

test("finds the place of a missing package in the MiKTeX log", () => {
  const log = `! LaTeX Error: File \`inventato.sty' not found.

Type X to quit or <RETURN> to proceed,
e2.tex:3: Emergency stop.
<read *>
l.3 \\begin
          {document}^^M
e2.tex:3:  ==> Fatal error occurred, no output PDF file produced!`;
  expect(summary(log)).toEqual([["tex.packageMissing", "inventato.sty", "e2.tex", 3]]);
});

test("accepts parentheses and drives in file names", () => {
  expect(summary("Articolo (1).tex:4: Missing $ inserted.")).toEqual([["tex.missingDollar", "", "Articolo (1).tex", 4]]);
  expect(summary("C:/tex/x.sty:12: Missing $ inserted.")).toEqual([["tex.missingDollar", "", "C:/tex/x.sty", 12]]);
});

test("joins the lines that LaTeX breaks at 79 characters", () => {
  const start = "main.tex:4: LaTeX Error: File `";
  const long = "figure/" + "x".repeat(79 - start.length - 7 - 3);
  expect(summary(`${start}${long}abc\ndef' not found.`)).toEqual([["tex.fileMissing", `${long}abcdef`, "main.tex", 4]]);
});

test("a clean log has no problems", () => {
  expect(findProblems("LaTeX2e <2025-11-01>\nPackage: hyperref 2025-01-01 v7.0: x\nOutput written on main.pdf")).toEqual([]);
});
