import type { EditorView } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { fromFolder } from "./complete";
import { up } from "./files";
import { explain, language, t } from "./i18n";
import { type Change, type Engine, engineOf, programChanges, rootChanges } from "./magic";
import { $, blocking, busy } from "./window";

interface Project {
  view: EditorView;
  file: () => { path: string; saved: string; flush: () => Promise<boolean>; discard: () => void } | undefined;
  documents: () => string[];
  /** The main document of the PDF in view. */
  shown: () => string;
  show: (path: string, text: string) => void;
  read: (path: string) => Promise<string>;
  write: (path: string, text: string, expected: string) => Promise<void>;
  /** Nothing compiles or opens until `release`. */
  hold: () => Promise<void>;
  release: () => void;
  replaced: () => Promise<void>;
  compile: () => void;
}

// Not the sentence about autosave: here nothing was changed.
const reason = (error: unknown) => (error === "read_only" ? t("error.setup_read_only") : explain(error));

/** The dialog of the main file and of the engine, which are written in the text itself. */
export class Setup {
  #dialog = $<HTMLDialogElement>("setup");
  #main = $<HTMLSelectElement>("setup-main");
  #engine = $<HTMLSelectElement>("setup-engine");
  #lualatex = $<HTMLInputElement>("setup-lualatex");
  /** What the dialog was opened on: only the values that differ are written. */
  #open = "";
  #wasMain = "";
  /** The engine of the main file that is selected. */
  #written: Engine = "pdflatex";
  /** Only the answer about the last main file counts. */
  #request = 0;

  constructor(private project: Project) {
    const button = $("pdf-options");
    button.title = t("pdf.optionsTitle");
    button.onclick = () => this.#show();
    this.#main.onchange = () => this.#readEngine(this.#main.value);
    this.#engine.onchange = () => this.#describe();
    this.#lualatex.onchange = () => this.#setLualatex(this.#lualatex.checked);
    $("setup-form").onsubmit = (event) => {
      event.preventDefault();
      this.#apply();
    };
  }

  /** The button under an error that asks for XeLaTeX. Returns why it did not work. */
  async useXelatex(main: string): Promise<string | undefined> {
    const open = this.project.file()?.path;
    if (open === undefined) return;
    let problem: string | undefined;
    await blocking(async () => {
      problem = await this.#write(open, main, undefined, "xelatex");
    });
    if (!problem) this.project.view.focus();
    return problem;
  }

  async #show() {
    const open = this.project.file()?.path;
    if (open === undefined) return;
    this.#open = open;
    const documents = this.project.documents();
    const main = await invoke<string>("main_file", { path: open, shown: this.project.shown() }).catch(() => "");
    if (this.project.file()?.path !== open || this.#dialog.open) return;
    this.#main.replaceChildren(...documents.map((path) => new Option(path, path)));
    this.#main.value = main;
    const tex = /\.tex$/i.test(open);
    this.#main.disabled = !tex;
    $("setup-main-hint").textContent = t(tex ? "setup.mainHint" : "setup.mainNeedsTex");
    $("setup-problem").textContent = "";
    $<HTMLDetailsElement>("setup-advanced").open = false;
    this.#allowed(await invoke<boolean>("lualatex_allowed").catch(() => false));
    await this.#readEngine(this.#main.value);
    this.#wasMain = this.#main.value;
    this.#dialog.showModal();
  }

  /** Shows what Rust says. It is Rust that keeps LuaLaTeX from running. */
  #allowed(allowed: boolean) {
    this.#lualatex.checked = allowed;
    this.#engine.querySelector<HTMLOptionElement>('[value="lualatex"]')!.disabled = !allowed;
    $("setup-lualatex-off").textContent = allowed ? "" : t("setup.lualatexOff");
  }

  async #setLualatex(allow: boolean) {
    let problem = "";
    await busy(this.#dialog, async () => {
      try {
        this.#allowed(await invoke<boolean>("set_lualatex", { allow, language }));
      } catch (error) {
        this.#allowed(!allow);
        problem = explain(error);
      }
      // A choice of LuaLaTeX not applied yet does not survive turning it off.
      await this.#readEngine(this.#main.value);
    });
    if (problem) $("setup-problem").textContent = problem;
    this.project.compile();
  }

  async #readEngine(main: string) {
    const request = ++this.#request;
    this.#engine.disabled = true;
    let engine: Engine = "pdflatex";
    let problem = "";
    if (main) {
      try {
        const open = main === this.project.file()?.path;
        engine = engineOf(open ? this.project.view.state.doc.toString() : await this.project.read(main));
      } catch (error) {
        problem = explain(error);
      }
    }
    if (request !== this.#request) return;
    this.#written = engine;
    this.#engine.value = engine;
    this.#engine.disabled = !main;
    $("setup-problem").textContent = problem;
    this.#describe();
  }

  #describe() {
    const main = this.#main.value;
    const opens = main && main !== this.#open && this.#engine.value !== this.#written;
    $("setup-opens").textContent = opens ? t("setup.opensMain", { file: main }) : "";
  }

  async #apply() {
    const open = this.#open;
    const main = this.#main.value;
    // Disabled while the engine of another main file is being read.
    if (!main || this.#engine.disabled) return;
    const root = main === this.#wasMain ? undefined : main === open ? null : fromFolder(up(open), main);
    // Compared with what that file says: choosing another main file alone never changes its engine.
    const engine = this.#engine.value === this.#written ? undefined : (this.#engine.value as Engine);
    if (root === undefined && !engine) return this.#dialog.close();
    let problem: string | undefined;
    await busy(this.#dialog, async () => {
      problem = await this.#write(open, main, root, engine);
      if (problem === undefined) this.#dialog.close();
    });
    if (problem !== undefined) {
      $("setup-problem").textContent = problem;
      this.project.compile();
    } else if (this.project.file()?.path === open) $("pdf-options").focus();
    else this.project.view.focus();
  }

  /**
   * All or nothing: the text on screen is saved, both files are checked, then changed through the
   * editor, so that the change can be undone. Returns why it did not work.
   */
  async #write(open: string, main: string, root: string | null | undefined, engine: Engine | undefined) {
    const { view, show, read, write } = this.project;
    const file = this.project.file();
    if (!file || file.path !== open) return explain("changed");
    // The reason is already in the window.
    if (!(await file.flush())) return $("problem-text").textContent!;
    await this.project.hold();
    const before = file.saved;
    let failed: string | undefined;
    try {
      // A file asked for a moment ago can have opened during the save.
      if (this.project.file()?.path !== open) throw "changed";
      const mainText = main === open ? before : await read(main);
      // Saving a file as it is fails if it is read only or changed by another program.
      if (root !== undefined) await write(open, before, before);
      if (engine) await write(main, mainText, mainText);

      const text = () => view.state.doc.toString();
      const change = async (changes: Change[]) => {
        const target = this.project.file()!;
        view.dispatch({ changes });
        if (await target.flush()) return;
        const why = $("problem-text").textContent!;
        target.discard();
        show(target.path, target.saved);
        throw why === t("error.read_only") ? "read_only" : { why };
      };
      // With the engine in the open file, that file is the main one: its root line can only go away.
      const changes =
        engine && main === open
          ? programChanges(text(), engine, root === null)
          : root === undefined
            ? []
            : rootChanges(text(), root);
      if (changes.length) await change(changes);
      if (engine && main !== open) {
        const written = file.saved;
        show(main, mainText);
        try {
          await change(programChanges(text(), engine));
        } catch (error) {
          if (written !== before) await write(open, before, written).catch(() => {});
          show(open, await read(open));
          throw error;
        }
      }
    } catch (error) {
      failed = typeof error === "object" && error && "why" in error ? String(error.why) : reason(error);
    }
    if (failed === undefined) await this.project.replaced();
    else this.project.release();
    return failed;
  }
}
