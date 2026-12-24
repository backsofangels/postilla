import { ChangeSet, Text } from "@codemirror/state";
import { expect, test } from "vitest";
import { type Change, engineOf, programChanges, rootChanges } from "./magic";

/** As CodeMirror applies them. */
const apply = (text: string, changes: Change[]) =>
  ChangeSet.of(changes, text.length, "\n").apply(Text.of(text.split("\n"))).toString();
const program = (text: string) => apply(text, programChanges(text, "xelatex"));

test("writes the engine as the first line, after the BOM", () => {
  expect(program("a\nb")).toBe("% !TEX program = xelatex\na\nb");
  expect(program("\uFEFFa")).toBe("\uFEFF% !TEX program = xelatex\na");
});

test("replaces program and TS-program lines among the first 20", () => {
  expect(program("\uFEFF% !TEX program = pdflatex\nb")).toBe("\uFEFF% !TEX program = xelatex\nb");
  expect(program("a\n%!TeX TS-program = lualatex")).toBe("a\n% !TEX program = xelatex");
  const at = (line: number) => "x\n".repeat(line - 1) + "% !TEX program = lualatex";
  expect(engineOf(at(20))).toBe("lualatex");
  expect(engineOf(at(21))).toBe("pdflatex");
  expect(program(at(20))).toBe(at(20).replace("lualatex", "xelatex"));
  expect(program(at(21))).toBe(`% !TEX program = xelatex\n${at(21)}`);
});

test("keeps the \\r of files with mixed line endings", () => {
  expect(program("% !TEX program = pdflatex\r\nb\nc")).toBe("% !TEX program = xelatex\r\nb\nc");
  expect(program("a\r\nb\nc")).toBe("% !TEX program = xelatex\r\na\r\nb\nc");
});

test("reads the engine like Rust does", () => {
  expect(engineOf("% !TEX program = XeLaTeX\r")).toBe("xelatex");
  expect(engineOf("% !TEX program = ../evil")).toBe("pdflatex");
});

test("writes and removes the root line", () => {
  const root = (text: string, path: string | null) => apply(text, rootChanges(text, path));
  expect(root("a", "../main.tex")).toBe("% !TEX root = ../main.tex\na");
  expect(root("% !TEX root = x.tex\r\na", "y.tex")).toBe("% !TEX root = y.tex\r\na");
  expect(root("\uFEFF% !TEX root = x.tex\r\na", null)).toBe("\uFEFFa");
  expect(root("a\n% !TEX root = x.tex", null)).toBe("a");
  expect(root("% !TEX root = x.tex\n%!TeX root=y.tex\na", null)).toBe("a");
  expect(root("a", null)).toBe("a");
});

test("removes the root line and adds the engine in one change", () => {
  const text = "% !TEX root = x.tex\na";
  expect(apply(text, programChanges(text, "xelatex", true))).toBe("% !TEX program = xelatex\na");
});

test("leaves a %&format line first", () => {
  expect(program("%&fmt\na")).toBe("%&fmt\n% !TEX program = xelatex\na");
  expect(program("\uFEFF%&fmt\r\na")).toBe("\uFEFF%&fmt\r\n% !TEX program = xelatex\r\na");
  expect(program("%&fmt")).toBe("%&fmt\n% !TEX program = xelatex\n");
  expect(apply("%&fmt\na", rootChanges("%&fmt\na", "m.tex"))).toBe("%&fmt\n% !TEX root = m.tex\na");
});

test("does not push another !TEX comment out of the first 20 lines", () => {
  const rows = "x\n".repeat(19);
  expect(program(`${rows}% !TEX root = m.tex\ny`)).toBe(`% !TEX program = xelatex\n% !TEX root = m.tex\n${rows}y`);
  const text = `${rows}% !TEX program = lualatex`;
  expect(engineOf(apply(text, rootChanges(text, "m.tex")))).toBe("lualatex");
  // A root line that goes away is not brought back.
  const root = `${rows}% !TEX root = m.tex`;
  expect(apply(root, programChanges(root, "xelatex", true))).toBe(`% !TEX program = xelatex\n${rows.slice(0, -1)}`);
});
