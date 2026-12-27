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

test("does not promise that MacTeX fetches a missing package", () => {
  const error = "./main.tex:2: LaTeX Error: File `inventato.sty' not found.";
  const key = (banner: string) => findProblems(`${banner}\n${error}`)[0].key;
  expect(key("This is pdfTeX, Version 3.14 (TeX Live 2026) (preloaded format=pdflatex)")).toBe("tex.packageMissingMac");
  expect(key("This is pdfTeX, Version 3.14 (MiKTeX 25.4)")).toBe("tex.packageMissing");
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

// From MiKTeX 25, which breaks the path of fontspec at 79 characters, in the middle of the line number.
test("asks for another engine when fontspec meets pdfLaTeX", () => {
  const log = String.raw`C:\Users\maria\AppData\Local\Programs\MiKTeX\tex/latex/fontspec\fontspec.sty:10
1: Fatal Package fontspec Error: The fontspec package requires either XeTeX or
(fontspec)                      LuaTeX.
(fontspec)                      
(fontspec)                      You must change your typesetting engine to,
(fontspec)                      e.g., "xelatex" or "lualatex" instead of
(fontspec)                      "latex" or "pdflatex".

Type <return> to continue.
 ...                                              
                                                  
l.101 \msg_fatal:nn {fontspec} {cannot-use-pdftex}
                                                  

LaTeX does not know anything more about this error, sorry.

Try typing <return> to proceed.
If that doesn't work, type X <return> to quit.

This is a fatal error: LaTeX will abort.



C:\Users\maria\AppData\Local\Programs\MiKTeX\tex/latex/fontspec\fontspec.sty:10
1: Emergency stop.
<read *> 
         
l.101 \msg_fatal:nn {fontspec} {cannot-use-pdftex}
                                                  
*** (cannot \read from terminal in nonstop modes)`;
  expect(summary(log)).toEqual([
    ["tex.needsUnicode", "", "C:/Users/maria/AppData/Local/Programs/MiKTeX/tex/latex/fontspec/fontspec.sty", 101],
  ]);
});

test.each([
  "eps.tex:4: Package pdftex.def Error: File `fig-eps-converted-to.pdf' not found: using draft setting.",
  "./ps.tex:4: LaTeX Error: Unknown graphics extension: .ps.",
])("explains a figure that is not converted: %s", (log) => {
  expect(findProblems(log)).toMatchObject([{ key: "tex.eps", line: 4 }]);
});

test("explains the figures that Postilla says it does not convert", () => {
  const log = "! Postilla: EPS/PS figures are not converted";
  expect(findProblems(log)).toMatchObject([{ key: "tex.eps", file: "", notice: false }]);
});

test("says that XeLaTeX does not draw PSTricks figures", () => {
  const loaded = "(C:/MiKTeX/tex/latex/pstricks/pstricks.sty\nPackage: pstricks 2023/01/01 v0.70";
  const keys = (log: string) => findProblems(log).map(({ key }) => key);
  expect(keys(`This is XeTeX, Version 3\n${loaded}`)).toEqual(["tex.pstricks"]);
  expect(keys(`This is pdfTeX, Version 3\n${loaded}`)).toEqual([]);
  expect(keys("This is XeTeX, Version 3\n(./main.tex)")).toEqual([]);
});
