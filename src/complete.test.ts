import { CompletionContext } from "@codemirror/autocomplete";
import { EditorState } from "@codemirror/state";
import { expect, test } from "vitest";
import { complete, fromFolder, NO_SYMBOLS, openEnvironment } from "./complete";

const symbols = {
  ...NO_SYMBOLS,
  labels: [{ name: "sec:uno", path: "a.tex" }],
  citations: [
    { key: "rossi:2025", author: "Rossi, Anna and Doe, J", title: "Reti di sensori", year: "2025" },
    { key: "doe-1", author: "Doe, J", title: "Altro", year: "2020" },
  ],
  commands: ["vett"],
  files: ["tesi/capitoli/uno.tex", "figure/nodo.png", "biblio.bib"],
};

/** The suggestions with the cursor where `|` is. */
function suggest(text: string, explicit = false) {
  const pos = text.indexOf("|");
  const doc = text.replace("|", "");
  const result = complete(new CompletionContext(EditorState.create({ doc }), pos, explicit), symbols, "tesi");
  return result && { typed: doc.slice(result.from, pos), labels: result.options.map((o) => o.label) };
}

test("finds citations by key, author or title, after a comma too", () => {
  expect(suggest("\\cite{|}")?.labels).toEqual(["rossi:2025", "doe-1"]);
  expect(suggest("\\citep[p.~3][]{doe-1, sensori ros|")).toEqual({ typed: "sensori ros", labels: ["rossi:2025"] });
  expect(suggest("\\cite{niente|}")).toBeNull();
});

test("finds labels, also the ones not saved yet", () => {
  expect(suggest("\\label{eq:nuova} \\eqref{|}")?.labels).toEqual(["sec:uno", "eq:nuova"]);
  expect(suggest("\\href{|}")).toBeNull();
});

test("writes paths as LaTeX expects them", () => {
  expect(suggest("\\input{|}")?.labels).toEqual(["capitoli/uno"]);
  expect(suggest("\\includegraphics[width=3cm]{no|}")?.labels).toEqual(["../figure/nodo.png"]);
  expect(suggest("\\bibliography{|}")?.labels).toEqual(["../biblio"]);
  expect(fromFolder("", "a/b.tex")).toBe("a/b.tex");
});

test("suggests commands but leaves new lines and comments alone", () => {
  expect(suggest("testo \\ve|")?.labels).toContain("\\vett");
  for (const text of ["\\\\|", "\\\\\\\\|", "\\item|", "% \\se|", "testo|", "50 \\% di testo|"]) expect(suggest(text), text).toBeNull();
  expect(suggest("50\\% \\se|")?.typed).toBe("\\se");
  expect(suggest("\\\\\\se|")?.typed).toBe("\\se");
});

test("closes the environment that is open", () => {
  expect(openEnvironment("\\begin{a}\\begin{b}\\end{b} % \\begin{c}\n")).toBe("a");
  expect(suggest("\\begin{table}\n\\begin{tabular}{l}\n\\end{|")?.labels).toEqual(["tabular"]);
  expect(suggest("\\end{|")).toBeNull();
});
