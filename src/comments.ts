import { type Extension, StateEffect, StateField, type Text } from "@codemirror/state";
import { Decoration, EditorView, keymap, showTooltip, type Tooltip, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { type Anchor, anchorAt, locate, type Position } from "./anchor";
import { withAuthor } from "./author";
import { language, t } from "./i18n";
import { offerPrograms } from "./programs";
import { element, visible } from "./window";

interface Message {
  id: string;
  /** Only in the first message. */
  place?: Anchor & { file: string };
  /** The first message, in all the others. */
  thread?: string;
  text: string;
  resolved?: boolean;
  author: string;
  date: string;
  /** The file it is about is no longer there. */
  missing: boolean;
}

interface Thread {
  first: Message & { place: Anchor & { file: string } };
  answers: Message[];
  resolved: boolean;
}

interface Placed {
  thread: Thread;
  position: Position | undefined;
}

interface Shown {
  placed: Placed[];
  /** The words a new comment is about, while the user writes it. */
  draft: { from: number; to: number } | undefined;
}

interface Project {
  view: () => EditorView;
  /** The open file. */
  path: () => string | undefined;
  showProblem: (error: unknown) => void;
  /** The number of open comments in each file, and of the resolved ones. */
  counted: (files: Map<string, number>, resolved: number, unread: string[]) => void;
}

const GAP = 8;
/** Beyond these a file full of crafted comments would freeze the window. */
const MAX_THREADS = 200;
const MAX_ANSWERS = 100;
/** Time to find all the comments of a file again: crafted ones must not freeze the window. */
// shortcut: comments beyond it show as lost until the file is reopened; move to a worker if real files get there.
const SEARCH_MS = 1000;
const dates = new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" });

const setThreads = StateEffect.define<Thread[]>();
const setDraft = StateEffect.define<{ from: number; to: number } | undefined>();

function place(threads: Thread[], doc: Text, known: Placed[]): Placed[] {
  let text: string | undefined;
  const until = performance.now() + SEARCH_MS;
  return threads.map((thread) => {
    // While the file is open the words are followed as they change: better than looking for them again.
    const before = known.find((other) => other.thread.first.id === thread.first.id);
    if (before) return { thread, position: before.position };
    text ??= doc.sliceString(0, undefined, "\n");
    return { thread, position: thread.first.missing ? undefined : locate(text, thread.first.place, until) };
  });
}

const newIn = (path: string) => `new ${path}`;

/** The comments beside the text, each one next to its words. */
export class Comments {
  #threads: Thread[] = [];
  #last = "";
  #showResolved = false;
  /** Texts not sent yet, by thread or by file: they survive when the file closes or changes. */
  #drafts = new Map<string, string>();
  /** The words each new comment is about. */
  #anchors = new Map<string, Anchor>();
  #request = 0;

  constructor(private project: Project) {}

  /** Forgets the project before another one opens. */
  reset() {
    this.#request++;
    this.#threads = [];
    this.#last = "";
    this.#drafts.clear();
    this.#anchors.clear();
    this.project.counted(new Map(), 0, []);
  }

  /** Some text would be lost by closing the project. */
  get unsent() {
    return [...this.#drafts.values()].some((text) => text.trim());
  }

  /** The new comment not sent yet goes with its file. */
  moved(from: string, to: string) {
    for (const drafts of [this.#drafts, this.#anchors] as Map<string, unknown>[]) {
      if (!drafts.has(newIn(from))) continue;
      drafts.set(newIn(to), drafts.get(newIn(from)));
      drafts.delete(newIn(from));
    }
  }

  /** Opens again the comment that was half written. Without its words, it goes at the top. */
  #draftIn(path: string, doc: Text) {
    const anchor = this.#anchors.get(newIn(path));
    if (!anchor || !this.#drafts.get(newIn(path))?.trim()) return undefined;
    return locate(doc.sliceString(0, undefined, "\n"), anchor) ?? { from: 0, to: 0 };
  }

  async refresh() {
    const request = ++this.#request;
    try {
      const found = await invoke<{ messages: Message[]; unread: string[] }>("list_comments");
      if (request !== this.#request) return;
      const now = JSON.stringify(found);
      if (now === this.#last) return this.#count(found.unread);
      this.#last = now;
      this.#threads = threadsOf(found.messages);
      this.#count(found.unread);
      this.#show();
    } catch (error) {
      if (request === this.#request) this.project.showProblem(error);
    }
  }

  toggleResolved() {
    this.#showResolved = !this.#showResolved;
    this.#show();
    return this.#showResolved;
  }

  #count(unread: string[]) {
    const files = new Map<string, number>();
    for (const { first, resolved } of this.#threads) {
      if (!resolved) files.set(first.place.file, (files.get(first.place.file) ?? 0) + 1);
    }
    this.project.counted(files, this.#threads.filter(({ resolved }) => resolved).length, unread);
  }

  /** Also the comments whose file is gone: otherwise nobody would see them again. */
  #of(path: string) {
    return this.#all(path).slice(0, MAX_THREADS);
  }

  /** Open ones first, so that the limit leaves out the resolved ones before. */
  #all(path: string) {
    const all = this.#threads.filter(
      ({ first, resolved }) => (first.place.file === path || first.missing) && (!resolved || this.#showResolved),
    );
    return all.sort((a, b) => Number(a.resolved) - Number(b.resolved));
  }

  #show() {
    const path = this.project.path();
    if (path) this.project.view().dispatch({ effects: setThreads.of(this.#of(path)) });
  }

  extension(path: string): Extension {
    const field = StateField.define<Shown>({
      create: ({ doc }) => ({ placed: place(this.#of(path), doc, []), draft: this.#draftIn(path, doc) }),
      update(shown, tr) {
        let { placed, draft } = shown;
        if (tr.docChanged) {
          const move = <T extends { from: number; to: number }>(range: T): T => {
            const from = tr.changes.mapPos(range.from, 1);
            return { ...range, from, to: Math.max(from, tr.changes.mapPos(range.to, -1)) };
          };
          placed = placed.map(({ thread, position }) => ({ thread, position: position && move(position) }));
          draft = draft && move(draft);
        }
        for (const effect of tr.effects) {
          if (effect.is(setThreads)) placed = place(effect.value, tr.state.doc, placed);
          if (effect.is(setDraft)) draft = effect.value;
        }
        return placed === shown.placed && draft === shown.draft ? shown : { placed, draft };
      },
      provide: (self) =>
        EditorView.decorations.from(self, ({ placed, draft }) => {
          const ranges = placed.flatMap(({ position }) => (position && position.from < position.to ? [position] : []));
          if (draft && draft.from < draft.to) ranges.push({ ...draft, found: true });
          return Decoration.set(
            ranges.map(({ from, to }) => Decoration.mark({ class: "cm-commented" }).range(from, to)),
            true,
          );
        }),
    });
    const begin = (view: EditorView) => {
      const { from, to } = view.state.selection.main;
      if (from === to) return false;
      this.#anchors.set(newIn(path), anchorAt(view.state.doc.sliceString(0, undefined, "\n"), from, to));
      view.dispatch({ effects: setDraft.of({ from, to }) });
      view.scrollDOM.querySelector<HTMLElement>(".margin .new textarea")?.focus();
      return true;
    };
    const button = StateField.define<Tooltip | null>({
      create: () => null,
      update: (_, { state }) => {
        const { head, empty } = state.selection.main;
        if (empty || state.field(field).draft) return null;
        return { pos: head, above: true, create: (view) => ({ dom: commentButton(() => begin(view)) }) };
      },
      provide: (self) => showTooltip.from(self),
    });
    const comments = this;
    const margin = ViewPlugin.define((view) => {
      const dom = element("aside", "", "margin");
      dom.ariaLabel = t("comments.title");
      view.scrollDOM.append(dom);
      const cards = new Map<string, { signature: string; dom: HTMLElement }>();

      const draw = () => {
        const { placed, draft } = view.state.field(field);
        const wanted: [string, string, () => HTMLElement][] = placed.map(({ thread, position }) => [
          thread.first.id,
          // Only what is drawn: this runs at every key.
          JSON.stringify([thread.first, thread.answers.slice(-MAX_ANSWERS), thread.answers.length, thread.resolved, position?.found]),
          () => comments.#card(thread, position),
        ]);
        if (draft) wanted.push(["new", "new", () => comments.#newCard(view, path, field)]);
        const hidden = comments.#all(path).length - MAX_THREADS;
        if (hidden > 0) wanted.push(["more", `more ${hidden}`, () => {
          const card = element("article", "", "note");
          card.append(leftOut(hidden));
          return card;
        }]);
        for (const [id, { dom }] of cards) {
          if (wanted.some(([other]) => other === id)) continue;
          dom.remove();
          cards.delete(id);
        }
        for (const [id, signature, make] of wanted) {
          const old = cards.get(id);
          if (old?.signature === signature) continue;
          const writing = old?.dom.contains(document.activeElement);
          const card = make();
          if (old) old.dom.replaceWith(card);
          else dom.append(card);
          cards.set(id, { signature, dom: card });
          if (writing) card.querySelector("textarea")?.focus();
        }
        document.getElementById("project")!.classList.toggle("with-comments", cards.size > 0);
      };

      const arrange = () =>
        view.requestMeasure({
          key: field,
          read: () => {
            const { placed, draft } = view.state.field(field);
            const top = view.scrollDOM.getBoundingClientRect().top - view.scrollDOM.scrollTop;
            const heightAt = (position: number | undefined) => {
              if (position === undefined) return 0;
              // A paragraph is one line of text on many lines of the window.
              const coords = view.coordsAtPos(position);
              return coords ? coords.top - top : view.lineBlockAt(position).top + view.documentTop - top;
            };
            const items = placed.map(({ thread, position }) => ({ id: thread.first.id, from: position?.from }));
            if (draft) items.push({ id: "new", from: draft.from });
            // Without words to go beside, it goes at the top.
            if (cards.has("more")) items.push({ id: "more", from: undefined });
            return items
              .map(({ id, from }) => ({ card: cards.get(id)?.dom, at: heightAt(from), order: from ?? -1 }))
              .sort((a, b) => a.order - b.order)
              .map(({ card, at }) => ({ card, at, height: card?.offsetHeight ?? 0 }));
          },
          write: (items) => {
            let free = GAP;
            for (const { card, at, height } of items) {
              const top = Math.max(at, free);
              if (card) card.style.top = `${top}px`;
              free = top + height + GAP;
            }
            dom.style.minHeight = `${free}px`;
          },
        });

      const sizes = new ResizeObserver(arrange);
      sizes.observe(dom);
      dom.oninput = arrange;
      draw();
      arrange();
      return {
        update(update: ViewUpdate) {
          const changed = update.startState.field(field) !== update.state.field(field);
          if (changed) draw();
          if (changed || update.geometryChanged || update.viewportChanged) arrange();
        },
        destroy() {
          sizes.disconnect();
          dom.remove();
          document.getElementById("project")!.classList.remove("with-comments");
        },
      };
    });
    return [field, button, margin, keymap.of([{ key: "Mod-Alt-m", run: begin, preventDefault: true }])];
  }

  #card(thread: Thread, position: Position | undefined) {
    const { first, answers, resolved } = thread;
    const card = element("article", "", "note");
    if (first.missing) card.append(element("p", t("comments.fileGone", { file: visible(first.place.file) }), "aside"));
    else if (!position?.found) card.append(element("p", t(position ? "comments.changed" : "comments.lost"), "aside"));
    if (!position?.found) card.append(element("q", visible(first.place.quote)));
    const older = answers.length - MAX_ANSWERS;
    for (const message of [first, ...answers.slice(-MAX_ANSWERS)]) {
      if (message.text) card.append(entry(message));
      if (message === first && older > 0) card.append(leftOut(older));
    }
    const send = (values: object) => this.#send({ thread: first.id, ...values }, first.id);
    if (resolved) {
      card.append(action(t("comments.reopen"), () => send({ resolved: false })));
      return card;
    }
    const field = this.#field(first.id, t("comments.answer", { who: visible(first.author) }));
    const buttons = element("div", "", "choice");
    const answer = action(t("comments.send"), async () => {
      if (!field.value.trim()) return field.focus();
      await send({ text: field.value.trim() });
    });
    // An answer written but not sent goes along.
    const resolve = action(t("comments.resolve"), () => send({ text: field.value.trim(), resolved: true }));
    buttons.append(answer, resolve);
    card.append(field, buttons);
    return card;
  }

  #newCard(view: EditorView, path: string, shown: StateField<Shown>) {
    const card = element("article", "", "note new");
    const key = newIn(path);
    const field = this.#field(key, t("comments.write"));
    const anchor = () => {
      const { draft } = view.state.field(shown);
      // When the words are gone, what they were still says what the comment is about.
      if (!draft || draft.from === draft.to) return this.#anchors.get(key);
      return anchorAt(view.state.doc.sliceString(0, undefined, "\n"), draft.from, draft.to);
    };
    field.addEventListener("input", () => {
      const now = anchor();
      if (now) this.#anchors.set(key, now);
    });
    const close = () => {
      this.#drafts.delete(key);
      this.#anchors.delete(key);
      view.dispatch({ effects: setDraft.of(undefined) });
      view.focus();
    };
    const buttons = element("div", "", "choice");
    const send = action(t("comments.comment"), async () => {
      const words = anchor();
      if (!field.value.trim() || !words) return field.focus();
      const place = { file: path, ...words };
      if (!(await this.#send({ place, text: field.value.trim() }, key))) return;
      if (this.project.path() === path) close();
    });
    buttons.append(send, action(t("comments.cancel"), close));
    card.append(field, buttons);
    return card;
  }

  #field(key: string, label: string) {
    const field = document.createElement("textarea");
    field.rows = 2;
    field.placeholder = field.ariaLabel = label;
    field.value = this.#drafts.get(key) ?? "";
    field.addEventListener("input", () => this.#drafts.set(key, field.value));
    return field;
  }

  /** `draft` is what the message was written in: once sent, it is no longer a draft. */
  async #send(message: object, draft: string) {
    try {
      const date = new Date().toISOString();
      const done = await withAuthor((author) => invoke("add_comment", { message: { ...message, date }, author }));
      if (done) {
        this.#drafts.delete(draft);
        await this.refresh();
      }
      return done;
    } catch (error) {
      this.project.showProblem(error);
      offerPrograms(error);
      return false;
    }
  }
}

function leftOut(n: number) {
  return element("p", t("comments.leftOut", { n: String(n) }), "aside");
}

export function threadsOf(messages: Message[]): Thread[] {
  const threads = new Map<string, Thread>();
  for (const message of messages) {
    if (message.place) threads.set(message.id, { first: { ...message, place: message.place }, answers: [], resolved: false });
  }
  for (const message of messages) {
    const thread = message.thread && threads.get(message.thread);
    if (!thread) continue;
    thread.answers.push(message);
    // An answer to a closed comment opens it again.
    thread.resolved = message.resolved ?? false;
  }
  return [...threads.values()];
}

function entry({ author, date, text }: Message) {
  const item = element("div");
  const line = element("p");
  const time = new Date(date);
  // Other programs can write these files too.
  line.append(element("strong", visible(author)), " ", element("time", Number.isNaN(time.getTime()) ? "" : dates.format(time)));
  item.append(line, element("p", visible(text), "said"));
  return item;
}

function action(label: string, run: () => unknown) {
  const button = element("button", label);
  button.type = "button";
  button.onclick = async () => {
    button.disabled = true;
    try {
      await run();
    } finally {
      button.disabled = false;
    }
  };
  return button;
}

function commentButton(run: () => void) {
  const button = element("button", t("comments.comment"), "comment-button");
  button.type = "button";
  button.title = "Ctrl+Alt+M";
  // The selection stays.
  button.onmousedown = (event) => event.preventDefault();
  button.onclick = run;
  return button;
}
