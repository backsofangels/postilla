import { type Extension, StateEffect, StateField, type Text } from "@codemirror/state";
import { EditorView, gutter, GutterMarker } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { language, t } from "./i18n";

/** Lines of the file on disk, counted from 1, both included. */
interface Place {
  from: number;
  to: number;
  author: string;
  date: string;
}

interface Changes {
  files: string[];
  places: Place[];
}

export interface Mark {
  from: number;
  to: number;
  title: string;
}

interface Project {
  view: () => EditorView;
  /** The open file, and whether what is on screen is also on disk. */
  file: () => { path: string; clean: boolean } | undefined;
  /** While true, the files are being replaced and nothing may read them. */
  blocked: () => boolean;
  /** The files changed by others. */
  listed: (files: string[]) => void;
  /** What to say about the line of the cursor. */
  here: (text: string) => void;
}

const RETRY = 1000;
const dates = new Intl.DateTimeFormat(language, { dateStyle: "medium" });
const setMarks = StateEffect.define<Mark[]>();

export function marksOf(places: Place[], doc: Text): Mark[] {
  const line = (n: number) => doc.line(Math.max(1, Math.min(n, doc.lines)));
  return places.map(({ from, to, author, date }) => {
    const time = new Date(date);
    return {
      from: line(from).from,
      to: line(Math.max(from, to)).to,
      title: t("others.here", { who: author, date: Number.isNaN(time.getTime()) ? date : dates.format(time) }),
    };
  });
}

export const marks = StateField.define<Mark[]>({
  create: () => [],
  update(value, tr) {
    if (tr.docChanged) {
      value = value.flatMap((mark) => {
        const from = tr.changes.mapPos(mark.from, 1);
        const to = Math.max(from, tr.changes.mapPos(mark.to, -1));
        // Words all deleted leave nothing to mark.
        return mark.from < mark.to && from === to ? [] : [{ ...mark, from, to }];
      });
    }
    for (const effect of tr.effects) if (effect.is(setMarks)) value = effect.value;
    return value;
  },
});

/** What the marks on the line that starts at `from` say. */
export function titleAt(doc: Text, value: Mark[], from: number): string {
  const { to } = doc.lineAt(from);
  return [...new Set(value.filter((mark) => mark.from <= to && mark.to >= from).map((mark) => mark.title))].join("\n");
}

class Marker extends GutterMarker {
  constructor(readonly title: string) {
    super();
  }
  eq(other: Marker) {
    return other.title === this.title;
  }
  toDOM() {
    const dom = document.createElement("span");
    dom.textContent = "▍";
    dom.title = this.title;
    return dom;
  }
}

/** The changes of the collaborators, beside the lines and never in the text. */
export class Others {
  files = new Set<string>();
  #request = 0;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private project: Project) {}

  extension(): Extension {
    return [
      marks,
      gutter({
        class: "cm-others",
        lineMarker: (view, line) => {
          const title = titleAt(view.state.doc, view.state.field(marks), line.from);
          return title ? new Marker(title) : null;
        },
        lineMarkerChange: ({ startState, state }) => startState.field(marks) !== state.field(marks),
      }),
      EditorView.updateListener.of(({ startState, state, selectionSet }) => {
        if (selectionSet || startState.field(marks) !== state.field(marks)) this.#here(state);
      }),
    ];
  }

  #here(state: EditorView["state"]) {
    const line = state.doc.lineAt(state.selection.main.head);
    this.project.here(titleAt(state.doc, state.field(marks), line.from));
  }

  /** Forgets the project before another one opens. */
  reset() {
    this.#request++;
    clearTimeout(this.#timer);
    this.#list([]);
    this.project.here("");
  }

  async refresh(): Promise<void> {
    const request = ++this.#request;
    clearTimeout(this.#timer);
    const later = () => {
      this.#timer = setTimeout(() => this.refresh(), RETRY);
    };
    const file = this.project.file();
    // The places are lines of the file on disk.
    if (this.project.blocked() || (file && !file.clean)) return later();
    const { doc } = this.project.view().state;
    let found: Changes;
    try {
      found = await invoke<Changes>("others_changes", { path: file?.path });
    } catch {
      return;
    }
    if (request !== this.#request) return;
    const view = this.project.view();
    if (this.project.file() !== file || (file && view.state.doc !== doc)) return later();
    this.#list(found.files);
    if (file) view.dispatch({ effects: setMarks.of(marksOf(found.places, view.state.doc)) });
  }

  #list(files: string[]) {
    this.files = new Set(files);
    this.project.listed(files);
  }
}
