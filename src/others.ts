import { type Extension, RangeSetBuilder, StateEffect, StateField, type Text } from "@codemirror/state";
import { EditorView, gutter, GutterMarker } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { language, t } from "./i18n";
import { visible } from "./window";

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
  /** There are older changes, not looked at. */
  more?: boolean;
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
  listed: (files: string[], more: boolean) => void;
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
      title: t("others.here", { who: visible(author), date: Number.isNaN(time.getTime()) ? date : dates.format(time) }),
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
    dom.title = this.title;
    return dom;
  }
}

/** The changes of the collaborators, beside the lines and never in the text. */
export class Others {
  files = new Set<string>();
  #request = 0;
  #again = false;
  #running: Promise<void> | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private project: Project) {}

  extension(): Extension {
    return [
      marks,
      gutter({
        class: "cm-others",
        markers: (view) => {
          const { doc } = view.state;
          const { from, to } = view.viewport;
          // The marks are gone through once, then each line only looks at those in sight.
          const near = view.state.field(marks).filter((mark) => mark.from <= to && mark.to >= from);
          const found = new RangeSetBuilder<GutterMarker>();
          for (let at = from; near.length && at <= to; ) {
            const line = doc.lineAt(at);
            const title = titleAt(doc, near, line.from);
            if (title) found.add(line.from, line.from, new Marker(title));
            at = line.to + 1;
          }
          return found.finish();
        },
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
    this.#again = false;
    clearTimeout(this.#timer);
    this.#list([]);
    this.project.here("");
  }

  /** One call at a time: what is asked meanwhile is asked again after it. */
  refresh(): Promise<void> {
    this.#again = true;
    return (this.#running ??= this.#run());
  }

  async #run() {
    try {
      while (this.#again) {
        this.#again = false;
        await this.#ask();
      }
    } finally {
      this.#running = undefined;
    }
  }

  async #ask() {
    const request = this.#request;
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
    if (this.#again || request !== this.#request) return;
    const view = this.project.view();
    if (this.project.file() !== file || (file && view.state.doc !== doc)) return later();
    this.#list(found.files, found.more);
    if (file) view.dispatch({ effects: setMarks.of(marksOf(found.places, view.state.doc)) });
  }

  #list(files: string[], more = false) {
    this.files = new Set(files);
    this.project.listed(files, more);
  }
}
