import { invoke } from "@tauri-apps/api/core";
import { explain, t } from "./i18n";
import { $, busy, element } from "./window";

interface Match {
  path: string;
  line: number;
  from: number;
  to: number;
  before: string;
  text: string;
  after: string;
}

interface Found {
  matches: Match[];
  total: number;
  files: string[];
  unread: string[];
}

interface Replaced {
  total: number;
  changed: string[];
  failed: string[];
}

interface Project {
  openAt: (path: string, line: number, from: number, to: number) => void;
  /** Saves the open text, runs `work` while nothing reads the files, then shows what is on disk. */
  changing: (work: () => Promise<void>) => Promise<boolean>;
  flush: () => Promise<boolean>;
  focusText: () => void;
}

const DELAY = 250;

/** The panel that finds and replaces words in every file of the project. */
export class ProjectSearch {
  #panel = $<HTMLDialogElement>("search-panel");
  #query = $<HTMLInputElement>("search-query");
  #with = $<HTMLInputElement>("search-with");
  #case = $<HTMLInputElement>("search-case");
  #found: Found | undefined;
  #request = 0;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private project: Project) {
    $("open-search").onclick = () => this.open();
    this.#query.oninput = () => {
      clearTimeout(this.#timer);
      this.#clear();
      this.#timer = setTimeout(() => this.#search(), DELAY);
    };
    this.#case.onchange = () => this.#search();
    $("search-form").onsubmit = (event) => {
      event.preventDefault();
      this.#search();
    };
    $("search-replace").onclick = () => this.#replace();
    $("search-undo").onclick = () => this.#undo();
    this.#panel.onclose = () => this.project.focusText();
    this.#panel.onkeydown = (event) => {
      if (event.key === "Escape") this.#panel.close();
    };
  }

  /** With an example, when the window already knows what to look for. */
  async open(query?: string, replacement?: string, note = "") {
    if (query !== undefined) this.#query.value = query;
    if (replacement !== undefined) this.#with.value = replacement;
    // Not modal: the text stays in view while the user goes through the results.
    if (!this.#panel.open) this.#panel.show();
    this.#query.select();
    $("search-undo").hidden = true;
    await this.#search();
    if (note) this.#say(note);
  }

  close() {
    this.#panel.close();
    this.#query.value = "";
    this.#clear();
  }

  #clear() {
    this.#request++;
    this.#found = undefined;
    $("search-results").replaceChildren();
    $<HTMLButtonElement>("search-replace").disabled = true;
    this.#say("");
  }

  async #search() {
    clearTimeout(this.#timer);
    this.#clear();
    const request = this.#request;
    const query = this.#query.value;
    if (!query || !(await this.project.flush())) return;
    try {
      const found = await invoke<Found>("search_project", { query, matchCase: this.#case.checked });
      if (request === this.#request) this.#show(found);
    } catch (error) {
      if (request === this.#request) this.#say(explain(error));
    }
  }

  #show(found: Found) {
    this.#found = found;
    const groups = new Map<string, HTMLElement>();
    for (const match of found.matches) {
      let group = groups.get(match.path);
      if (!group) {
        group = element("li");
        group.append(element("h3", match.path), element("ul"));
        groups.set(match.path, group);
      }
      const button = element("button");
      button.type = "button";
      button.append(match.before, element("mark", match.text), match.after);
      button.title = t("tex.at", { file: match.path, line: String(match.line) });
      button.onclick = () => this.project.openAt(match.path, match.line, match.from, match.to);
      const item = element("li");
      item.append(button);
      group.querySelector("ul")!.append(item);
    }
    $("search-results").replaceChildren(...groups.values());
    const notes = [
      found.total
        ? t("search.found", { n: String(found.total), files: String(found.files.length) })
        : t("search.none"),
    ];
    if (found.total > found.matches.length) notes.push(t("search.first", { n: String(found.matches.length) }));
    if (found.unread.length) notes.push(t("search.unread", { files: found.unread.join(", ") }));
    this.#say(notes.join(" "));
    $<HTMLButtonElement>("search-replace").disabled = !found.total;
  }

  async #replace() {
    const found = this.#found;
    if (!found) return;
    const values = { query: this.#query.value, matchCase: this.#case.checked, with: this.#with.value };
    await this.#change(async () => {
      const done = await invoke<Replaced>("replace_in_project", { ...values, files: found.files });
      const text = t("search.replaced", { n: String(done.total), files: String(done.changed.length) });
      $("search-undo").hidden = !done.changed.length;
      return done.failed.length ? `${text} ${t("search.failed", { files: done.failed.join(", ") })}` : text;
    });
  }

  async #undo() {
    await this.#change(async () => {
      const kept = await invoke<string[]>("undo_replacement");
      $("search-undo").hidden = true;
      return kept.length ? t("search.notUndone", { files: kept.join(", ") }) : t("search.undone");
    });
  }

  async #change(work: () => Promise<string>) {
    await busy(this.#panel, async () => {
      let message = "";
      try {
        const done = await this.project.changing(async () => {
          message = await work();
        });
        if (!done) return;
      } catch (error) {
        message = explain(error);
      }
      this.#clear();
      this.#say(message);
    });
  }

  #say(text: string) {
    $("search-status").textContent = text;
  }
}
