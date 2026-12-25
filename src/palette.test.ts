import { EditorState } from "@codemirror/state";
import { expect, test } from "vitest";
import { found, insertion } from "./palette";
import { plainMath } from "./prose";

/** `^` is the cursor. */
const at = (text: string) => plainMath(text.replace("^", ""), text.indexOf("^"));

test.each(["uno ^ due", "$a$^", "^$a$", "costa \\$ 5 ^", "costa $ tanto\n\n^", "a % b\n^", "\\item ^"])("wraps in %j", (text) => {
  expect(at(text)).toBe(true);
});

test.each([
  "$^$", "$a ^ b$", "$$ x ^ $$", "\\[ x ^ \\]", "a $x + ^", "\\( x ^", "\\[ x ^", "% nota ^", "\\verb|a^b|",
  "\\begin{equation}\n x ^\n\\end{equation}", "\\begin{equation}\n x ^", "\\begin{verbatim}\n^\n\\end{verbatim}",
  "\\cite{^}", "^\\documentclass{article}\n\\begin{document}\n\\end{document}",
  "\\documentclass{article}\n^\n\\begin{document}",
])("stays bare in %j", (text) => {
  expect(at(text)).toBe(false);
});

/** `^` is the cursor, or the two ends of the selection. */
function typed(text: string, symbol: string) {
  const anchor = text.indexOf("^");
  const head = text.lastIndexOf("^") - (text.lastIndexOf("^") > anchor ? 1 : 0);
  const state = EditorState.create({ doc: text.replace(/\^/g, ""), selection: { anchor, head } });
  const next = state.update(insertion(state, symbol)).state;
  const cursor = next.selection.main.head;
  return `${next.sliceDoc(0, cursor)}^${next.sliceDoc(cursor)}`;
}

test.each([
  ["a ^", "\\alpha", "a $\\alpha$^"],
  ["a ^", "\\sqrt{|}", "a $\\sqrt{^}$"],
  ["$^$", "\\alpha", "$\\alpha ^$"],
  ["$^$", "\\frac{|}{}", "$\\frac{^}{}$"],
  ["a ^xy^", "\\sqrt{|}", "a $\\sqrt{xy}$^"],
  ["a ^$x$^", "\\sqrt{|}", "a $\\sqrt{x}$^"],
  ["a ^x^", "\\frac{|}{}", "a $\\frac{x}{^}$"],
  ["$^x^$", "\\sqrt{|}", "$\\sqrt{x}^$"],
  ["$a$^", "\\beta", "$a\\beta $^"],
  ["^$a$", "\\beta", "$\\beta$^ $a$"],
])("in %j writes %s", (text, symbol, result) => {
  expect(typed(text, symbol)).toBe(result);
});

test("searches every group", () => {
  expect(found("greek", "rightarrow").map(({ insert }) => insert)).toContain("\\Rightarrow");
  expect(found("greek", "")[0].insert).toBe("\\alpha");
  for (const name of ["\\iint", "\\implies"]) expect(found("", name)[0].package).toBe("amsmath");
  expect(found("sets", "mathbb").every((symbol) => symbol.package === "amssymb")).toBe(true);
});
