import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { bracketMatching, HighlightStyle, StreamLanguage, syntaxHighlighting } from "@codemirror/language";
import { stex } from "@codemirror/legacy-modes/mode/stex";
import { EditorState, type Extension } from "@codemirror/state";
import {
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightSpecialChars,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { find, findPhrases } from "./find";
import { t } from "./i18n";

const colors = HighlightStyle.define([
  { tag: [tags.tagName, tags.atom], color: "var(--blue)" },
  { tag: [tags.keyword, tags.special(tags.variableName)], color: "var(--green)" },
  { tag: tags.comment, color: "var(--muted)", fontStyle: "italic" },
  { tag: tags.invalid, color: "var(--red)" },
]);

const latex = StreamLanguage.define(stex);

/**
 * CodeMirror turns every line ending into its own. This gives back the ones the
 * file had, otherwise a single edit would change every line of the file.
 */
export function lineEndings(text: string): { extension: Extension; join: string } {
  if (!/\r/.test(text)) return { extension: [], join: "\n" };
  if (!/\r(?!\n)|(?<!\r)\n/.test(text)) return { extension: [], join: "\r\n" };
  // Mixed endings: split on \n only, so each \r stays in the text as it is.
  return { extension: EditorState.lineSeparator.of("\n"), join: "\n" };
}

/** A new state for each file, so that undo never crosses from one file to another. */
export function createState(
  path: string,
  text: string,
  onChange: (text: () => string) => void,
  extra: Extension = [],
  latexOnly: Extension = [],
): EditorState {
  const { extension, join } = lineEndings(text);
  return EditorState.create({
    doc: text,
    extensions: [
      extension,
      lineNumbers(),
      highlightSpecialChars(),
      history(),
      drawSelection(),
      bracketMatching(),
      highlightActiveLine(),
      find,
      extra,
      keymap.of([...defaultKeymap, ...historyKeymap]),
      EditorView.lineWrapping,
      EditorView.contentAttributes.of({ "aria-label": t("editor.label", { file: path }) }),
      EditorState.phrases.of({
        "Control character": t("editor.controlCharacter"),
        "Selection deleted": t("editor.selectionDeleted"),
        ...findPhrases,
      }),
      /\.(tex|sty|cls|ltx|tikz)$/i.test(path) ? [latex, latexOnly] : [],
      syntaxHighlighting(colors),
      EditorView.updateListener.of(({ docChanged, state }) => {
        if (docChanged) onChange(() => state.doc.sliceString(0, undefined, join));
      }),
    ],
  });
}
