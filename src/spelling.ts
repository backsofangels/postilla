import { Compartment } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import { type Range, skipped } from "./prose";

const KEY = "postilla.spelling";
const unmarked = Decoration.mark({ attributes: { spellcheck: "false" } });
const compartment = new Compartment();

/** The parts of the skipped ranges that are on screen. */
export function unchecked(ranges: Range[], visible: readonly { from: number; to: number }[]) {
  return visible.flatMap((view) =>
    ranges
      .filter(({ from, to }) => from < view.to && to > view.from)
      .map(({ from, to }) => ({ from: Math.max(from, view.from), to: Math.min(to, view.to) })),
  );
}

const marks = (view: EditorView, ranges: Range[]) =>
  Decoration.set(unchecked(ranges, view.visibleRanges).map(({ from, to }) => unmarked.range(from, to)));

/** shortcut: the whole file is scanned at each change, make it incremental if typing in huge files lags. */
const plugin = ViewPlugin.fromClass(
  class {
    ranges: Range[];
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.ranges = skipped(view.state.doc.toString());
      this.decorations = marks(view, this.ranges);
    }
    update({ view, docChanged, viewportChanged }: ViewUpdate) {
      if (docChanged) this.ranges = skipped(view.state.doc.toString());
      if (docChanged || viewportChanged) this.decorations = marks(view, this.ranges);
    }
  },
  { decorations: (value) => value.decorations },
);

const checked = [EditorView.contentAttributes.of({ spellcheck: "true" }), plugin];

export const spellingOn = () => localStorage.getItem(KEY) !== "off";

/** For the state of a .tex file. */
export const spelling = () => compartment.of(spellingOn() ? checked : []);

export function toggleSpelling(view: EditorView) {
  const on = !spellingOn();
  localStorage.setItem(KEY, on ? "on" : "off");
  view.dispatch({ effects: compartment.reconfigure(on ? checked : []) });
}
