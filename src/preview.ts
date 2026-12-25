import { invoke } from "@tauri-apps/api/core";
import { explain, language, t } from "./i18n";
import { offerPrograms } from "./programs";
import { PdfView, type Point } from "./pdf";
import { findProblems, type Problem } from "./problems";
import type { Place } from "./reveal";

interface Outcome {
  main: string;
  ok: boolean;
  pdf: boolean;
  missing_tool: string | null;
  log: string;
  /** Nothing ran: the user has to trust the project first. */
  needs_permission: boolean;
  /** Nothing ran: the article asks for LuaLaTeX, which is off. */
  lualatex_off: boolean;
}

const $ = (id: string) => document.getElementById(id)!;

/** After this the user may think that nothing is happening. */
const LONG = 8000;

/** The PDF next to the text: compiles, shows the result and explains the errors. */
export class Preview {
  #pdf = new PdfView(
    $("pdf-pages") as HTMLDivElement,
    (point) => this.#find(point),
    () => this.#showZoom(),
  );
  /** The document in view, and whether its PDF came from a run without errors. */
  #main = "";
  #shown: "none" | "partial" | "good" = "none";
  #path = "";
  #running = false;
  #again = false;
  #asked = false;
  /** While the files on disk are being replaced. */
  #paused = false;
  /** The files changed, or a run was cut short, and nothing was compiled after that. */
  #stale = false;
  #done = Promise.resolve();
  /** Changes with the project, so that late results of the old one are ignored. */
  #project = 0;
  /** The last request to show a line: only its answer counts. */
  #request = 0;
  /** While the pages and the data about them may belong to two different runs. */
  #loading = false;
  #noteFrame = 0;
  /** Said by the next run, which otherwise empties the note. */
  #nextNote = "";
  /** The document that waits for that permission. */
  #waiting = "";
  /** While the dialog that asks for it is open. */
  #asking = false;
  /** While the dialog that saves the PDF is open. */
  #downloading = false;

  constructor(
    private openAt: (path: string, line: number) => void,
    private shownChanged: () => void,
    private useXelatex: (main: string) => Promise<string | undefined>,
  ) {
    $("pdf-stop").onclick = () => {
      this.#again = false;
      invoke("stop_compile");
    };
    $("pdf-download").onclick = () => this.#download();
    $("pdf-zoom-out").onclick = () => this.#zoomBy(-1);
    $("pdf-zoom-in").onclick = () => this.#zoomBy(1);
    $("pdf-fit").onclick = () => this.#fit();
    $("pdf-pages").closest("section")!.addEventListener("keydown", (event) => {
      const { key, ctrlKey, metaKey, altKey } = event;
      if (!(ctrlKey || metaKey) || altKey || !this.hasPdf) return;
      if (key === "+" || key === "=") this.#zoomBy(1);
      else if (key === "-") this.#zoomBy(-1);
      else if (key === "0") this.#fit();
      else return;
      event.preventDefault();
    });
    this.#showEmpty();
  }

  get running() {
    return this.#running;
  }

  /** Of the PDF in view, or of the first one while it waits for the permission. */
  get main() {
    return this.#main || this.#waiting;
  }

  get hasPdf() {
    return this.#shown !== "none";
  }

  /** The line asked about is no longer the one in view. */
  forget() {
    this.#request++;
    this.#note("");
  }

  /** Brings the PDF to where `line` of `path` is printed. It does not compile. */
  async reveal(path: string, line: number) {
    if (this.#shown === "none") return;
    const request = ++this.#request;
    this.#note("");
    this.#pdf.unmark();
    try {
      const place = await invoke<Place | null>("find_in_pdf", { path, line });
      if (request !== this.#request || !this.hasPdf) return;
      // The note is empty here, so it cannot move the pages after they are centred.
      this.#note("");
      if (place && this.#pdf.reveal(place)) this.#note(t("pdf.page", { n: String(place.page) }), true);
      else this.#note(t("pdf.notFound"));
    } catch (error) {
      if (request === this.#request) this.#note(explain(error));
    }
  }

  /** Opens the line that is printed at `point`. */
  async #find({ page, x, y }: Point) {
    if (this.#shown === "none" || this.#loading) return;
    const request = ++this.#request;
    this.#note("");
    this.#pdf.unmark();
    try {
      const source = await invoke<{ path: string; line: number } | null>("find_in_source", { page, x, y });
      if (request !== this.#request || !this.hasPdf) return;
      if (source) this.openAt(source.path, source.line);
      else this.#note(t("pdf.noSource"));
    } catch (error) {
      if (request === this.#request) this.#note(explain(error));
    }
  }

  /** Written a frame later, so that the same sentence is announced again. */
  #note(text: string, unseen = false) {
    cancelAnimationFrame(this.#noteFrame);
    const note = $("pdf-note");
    note.textContent = "";
    note.classList.toggle("clip", unseen);
    if (text) this.#noteFrame = requestAnimationFrame(() => (note.textContent = text));
  }

  #show(shown: "none" | "partial" | "good") {
    this.#shown = shown;
    $("pdf-download").hidden = $("zoom").hidden = shown === "none";
    this.shownChanged();
  }

  async #download() {
    if (this.#downloading) return;
    this.#downloading = true;
    const project = this.#project;
    try {
      const file = await invoke<string | null>("save_pdf");
      if (file && project === this.#project) this.#note(t("pdf.downloaded", { file }));
    } catch (error) {
      if (project === this.#project) this.#note(explain(error));
    } finally {
      this.#downloading = false;
    }
  }

  #zoomBy(direction: 1 | -1) {
    if (this.#pdf.zoomBy(direction)) this.#sayZoom();
  }

  #fit() {
    this.#pdf.fit();
    this.#sayZoom();
  }

  /** Only after the user zooms: compiling and resizing stay silent. */
  #sayZoom() {
    const zoom = this.#pdf.zoom;
    if (zoom) this.#note(t("zoom.level", { n: String(zoom.percent) }), true);
  }

  #showZoom() {
    const zoom = this.#pdf.zoom;
    if (!zoom) return;
    const n = String(zoom.percent);
    $("pdf-fit").textContent = `${n}%`;
    $("pdf-fit").ariaLabel = t("zoom.fit", { n });
    $("pdf-zoom-out").ariaDisabled = String(!zoom.canZoomOut);
    $("pdf-zoom-in").ariaDisabled = String(!zoom.canZoomIn);
  }

  /** Compiles only if `path` belongs to another document than the one in view, or that one is old. */
  async follow(path: string) {
    const project = this.#project;
    try {
      const main = await invoke<string>("main_file", { path, shown: this.#main });
      if (project === this.#project && (main !== (this.#waiting || this.#main) || this.#stale)) await this.compile(path);
    } catch (error) {
      if (project === this.#project && this.#shown === "none" && !this.#running) this.#say(explain(error));
    }
  }

  /** One run at a time. Requests during a run become a single new run at the end. */
  async compile(path: string, asked = false) {
    // Kept for the next run: requests made during a run are merged.
    this.#asked ||= asked;
    this.#path = path;
    this.#again = true;
    if (!this.#running) this.#done = this.#runAll();
    await this.#done;
  }

  async #runAll() {
    this.#running = true;
    while (this.#again && !this.#paused) {
      this.#again = false;
      this.#stale = false;
      await this.#run();
    }
    this.#running = false;
  }

  /** LaTeX keeps files open, and on Windows nobody can replace them until it ends. */
  async pause() {
    this.#paused = true;
    // Repeated because the run may not have started its program yet.
    while (this.#running) {
      await invoke("stop_compile");
      await Promise.race([this.#done, new Promise((resolve) => setTimeout(resolve, 200))]);
    }
  }

  /** Requests made during the pause wait for the next `compile`. */
  resume() {
    this.#paused = false;
    this.#stale = true;
  }

  reset() {
    this.#asked = false;
    this.#project++;
    this.#again = false;
    if (this.#running) invoke("stop_compile");
    this.#main = "";
    this.#waiting = "";
    this.forget();
    this.#show("none");
    this.#pdf.clear();
    this.#pdf.fit();
    this.#showEmpty();
  }

  async #run() {
    const project = this.#project;
    const asked = this.#asked;
    this.#asked = false;
    this.#note(this.#nextNote);
    this.#nextNote = "";
    const running = () => {
      this.#say(t("pdf.running"));
      $("pdf-stop").hidden = false;
    };
    // While waiting for the permission the answer comes at once, and saying this would only flicker.
    const soon = this.#waiting ? setTimeout(running, 500) : (running(), undefined);
    const long = setTimeout(() => {
      if (project === this.#project) this.#say(t("pdf.runningLong"));
    }, LONG);
    try {
      const outcome = await invoke<Outcome>("compile", {
        path: this.#path,
        shown: this.#main,
      });
      if (project === this.#project) await this.#showOutcome(outcome, project);
    } catch (error) {
      if (project !== this.#project) return;
      this.#waiting = "";
      this.#say(error === "stopped" ? t("pdf.stopped") : explain(error));
      if (asked) offerPrograms(error);
    } finally {
      clearTimeout(soon);
      clearTimeout(long);
      $("pdf-stop").hidden = true;
    }
  }

  /** The PDF in view stays as it is. */
  #ask({ main }: Outcome) {
    const below = main === this.#main ? { none: "", partial: t("pdf.partial"), good: t("pdf.keptLast") }[this.#shown] : "";
    const status = `${t("pdf.needsPermission")} ${below}`.trim();
    // Every save asks again: nothing is rebuilt or announced twice.
    if ($("pdf-status").textContent !== status) this.#say(status);
    if (this.#waiting === main) return;
    this.#waiting = main;
    // Compiling can run code of the project: the warning is in the dialog that the button opens.
    const item = document.createElement("li");
    item.className = "notice";
    item.append(this.#button(t("pdf.askTrust"), () => this.#askTrust()));
    $("pdf-problems").replaceChildren(item);
    $("pdf-problems").hidden = false;
  }

  /** The PDF in view stays as it is. */
  #refuse(main: string) {
    const below = main === this.#main ? { none: "", partial: t("pdf.partial"), good: t("pdf.keptLast") }[this.#shown] : "";
    this.#say(`${t("pdf.lualatexOff", { file: main })} ${below}`.trim());
    const item = document.createElement("li");
    item.className = "notice";
    item.append(this.#xelatexButton(main));
    $("pdf-problems").replaceChildren(item);
    $("pdf-problems").hidden = false;
  }

  #xelatexButton(main: string) {
    return this.#button(t("tex.useXelatex"), async () => {
      const failed = await this.useXelatex(main);
      if (!failed) return;
      // The run that was cut short to write the choice starts again.
      this.#nextNote = failed;
      this.compile(this.#path);
    });
  }

  /** Rust asks and remembers the answer, until a project is opened again, or a sync or a restore changes its files. */
  async #askTrust() {
    if (this.#asking) return;
    this.#asking = true;
    const project = this.#project;
    // Read now: a run that fails while the dialog is open forgets it.
    const main = this.#waiting;
    try {
      const trusted = await invoke<boolean>("trust_project", { language });
      if (!trusted || project !== this.#project) return;
      $("pdf-compile").focus();
      // The question is answered: it goes away now, not at the end of the run.
      this.#waiting = "";
      $("pdf-problems").hidden = true;
      $("pdf-compile").click();
      // That saves the open file first, and does nothing without one.
      if ($("editor").hidden) this.compile(main, true);
    } catch (error) {
      if (project === this.#project) {
        this.#say(explain(error));
        offerPrograms(error);
      }
    } finally {
      this.#asking = false;
    }
  }

  #button(text: string, onclick: () => void) {
    const button = document.createElement("button");
    button.textContent = text;
    button.onclick = onclick;
    return button;
  }

  async #showOutcome(outcome: Outcome, project: number) {
    if (outcome.needs_permission) return this.#ask(outcome);
    this.#waiting = "";
    if (outcome.lualatex_off) return this.#refuse(outcome.main);
    if (outcome.main !== this.#main) {
      this.#main = outcome.main;
      this.#show("none");
      this.#pdf.clear();
    }
    // While the user is halfway through a command, the last good PDF is more useful than a broken one.
    let unreadable = false;
    if (outcome.ok || (outcome.pdf && this.#shown !== "good")) {
      try {
        this.#loading = true;
        const data = await invoke<ArrayBuffer>("read_pdf");
        if (project !== this.#project) return;
        await this.#pdf.show(data);
        this.#loading = false;
        // An answer still on its way was found in the old PDF.
        this.#request++;
        this.#show(outcome.ok ? "good" : "partial");
      } catch {
        unreadable = true;
      }
      if (project !== this.#project) return;
      // Rust would save the new bytes, which cannot be read.
      if (unreadable) $("pdf-download").hidden = true;
    }

    const file = outcome.main;
    if (outcome.ok) this.#say(unreadable ? t("pdf.unreadable") : t("pdf.done", { file }));
    else {
      const below = { none: "", partial: t("pdf.partial"), good: t("pdf.keptLast") }[this.#shown];
      this.#say(`${t("pdf.failed", { file })}. ${below}`.trim());
    }
    this.#list(outcome);
  }

  #list({ ok, main, log, missing_tool }: Outcome) {
    const items: HTMLElement[] = [];
    if (missing_tool) items.push(this.#item(t("tex.missingTool", { name: missing_tool })));
    const problems = findProblems(log);
    // The folder of the document is where LaTeX counts its paths from.
    const folder = main.slice(0, main.lastIndexOf("/") + 1);
    for (const problem of problems) {
      const item = this.#problem(problem, folder);
      if (problem.key === "tex.needsUnicode") item.append(this.#xelatexButton(main));
      items.push(item);
    }
    // Notices alone do not explain a failure.
    if (!ok && items.every((item) => item.classList.contains("notice"))) items.unshift(this.#item(t("tex.unknown")));
    $("pdf-problems").replaceChildren(...items);
    $("pdf-problems").hidden = !items.length;
  }

  #problem({ key, name, file, line, original, notice }: Problem, folder: string) {
    const item = this.#item(t(key, { name }));
    item.classList.toggle("notice", notice);
    const detail = document.createElement("small");
    detail.textContent = original;
    item.append(detail);
    if (file) {
      // An absolute path is a file of LaTeX itself, which the user cannot correct.
      const outside = /^(?:[A-Za-z]:)?\//.test(file);
      const path = outside ? file : folder + file;
      const place = document.createElement(outside ? "strong" : "button");
      place.textContent = t("tex.at", { file: path, line: String(line) });
      if (!outside) place.onclick = () => this.openAt(path, line);
      item.prepend(place);
    }
    return item;
  }

  #item(text: string) {
    const item = document.createElement("li");
    const sentence = document.createElement("span");
    sentence.textContent = text;
    item.append(sentence);
    return item;
  }

  #say(text: string) {
    $("pdf-status").textContent = text;
  }

  #showEmpty() {
    $("pdf-problems").hidden = true;
    this.#say(t("pdf.empty"));
  }
}
