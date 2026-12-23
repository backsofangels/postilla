import { invoke } from "@tauri-apps/api/core";
import { explain, type Key, language, t } from "./i18n";

interface Change {
  path: string;
  old: string | null;
  kind: "added" | "deleted" | "modified" | "renamed";
}

interface Status {
  started: boolean;
  changes: Change[];
  separate: string[];
}

interface Version {
  id: string;
  author: string;
  mine: boolean;
  date: string;
  message: string;
}

type Piece = { same: string } | { removed: string } | { added: string } | "gap";

interface Comparison {
  binary: boolean;
  cut: boolean;
  pieces: Piece[];
}

interface Author {
  name: string;
  email: string;
}

/** What the rest of the window does for the versions. */
interface Project {
  name: () => string;
  /** Writes the open text to disk. False if it cannot. */
  flush: () => Promise<boolean>;
  blocking: (work: () => Promise<void>) => Promise<void>;
  /** Stops what reads the files, until `replaced`. */
  pause: () => Promise<void>;
  /** The files on disk may be other ones now. */
  replaced: () => Promise<void>;
  say: (text: string) => void;
}

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

const PAGE = 100;
/** Files shown at once: the others open with a click. */
const OPEN_FILES = 10;
const LISTED_FILES = 12;

const dates = new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" });

/** The panel that saves a version, and the history with its comparisons. */
export class Versions {
  #save = $<HTMLDialogElement>("save-panel");
  #history = $<HTMLDialogElement>("history");
  #author = $<HTMLDialogElement>("author");
  #versions: Version[] = [];
  #selected: Version | undefined;
  #withNow = false;
  /** Grows with each selection, so that a slow answer never covers a later one. */
  #request = 0;

  constructor(private project: Project) {
    $("open-save").onclick = () => this.#openSave();
    $("open-history").onclick = () => this.#openHistory();
    for (const button of document.querySelectorAll<HTMLElement>("dialog [data-close]")) {
      button.onclick = () => button.closest("dialog")!.close();
    }
    $("save-form").onsubmit = (event) => {
      event.preventDefault();
      this.#saveVersion();
    };
    $("restore").onclick = () => this.#restore();
    $("show-this").onclick = () => this.#compareWith(false);
    $("show-now").onclick = () => this.#compareWith(true);
    $("more-versions").onclick = () => this.#loadMore();
  }

  async #openSave() {
    if (!(await this.project.flush())) return;
    const message = $<HTMLInputElement>("version-message");
    try {
      const { started, changes, separate } = await invoke<Status>("versions_status");
      const names = changes.slice(0, LISTED_FILES).map((change) => listItem(describe(change)));
      const others = changes.length - names.length;
      if (others > 0) names.push(listItem(t("save.others", { n: String(others) })));
      $("save-files").replaceChildren(...names);
      const notes: string[] = [];
      if (!changes.length) notes.push(t("error.no_changes"));
      else if (!started) notes.push(t("save.first", { folder: this.project.name() }));
      if (separate.length) notes.push(t("save.separate", { files: separate.join(", ") }));
      $("save-note").textContent = notes.join(" ");
      $("save-problem").textContent = "";
      $("save-fields").hidden = !changes.length;
      message.value = "";
      this.#save.showModal();
      if (changes.length) message.focus();
    } catch (error) {
      $("save-note").textContent = "";
      $("save-problem").textContent = explain(error);
      $("save-fields").hidden = true;
      this.#save.showModal();
    }
  }

  async #saveVersion() {
    const message = $<HTMLInputElement>("version-message").value.trim();
    await this.#busy(this.#save, async () => {
      try {
        const done = await this.#withAuthor((author) => invoke("save_version", { message, author }));
        if (!done) return;
        this.#save.close();
        this.project.say(t("status.versionSaved"));
      } catch (error) {
        $("save-problem").textContent = explain(error);
      }
    });
  }

  async #openHistory() {
    if (!(await this.project.flush())) return;
    $("history-title").textContent = t("history.of", { name: this.project.name() });
    this.#withNow = false;
    this.#versions = [];
    this.#showVersions();
    this.#select(undefined);
    this.#say("");
    this.#history.showModal();
    await this.#reload();
  }

  async #reload() {
    this.#versions = [];
    if (await this.#loadMore()) this.#select(this.#versions[0]);
  }

  async #loadMore() {
    try {
      const page = await invoke<Version[]>("list_versions", { skip: this.#versions.length });
      this.#versions.push(...page);
      this.#showVersions();
      $("more-versions").hidden = page.length < PAGE;
      if (!this.#versions.length) this.#say(t("history.empty"));
      return true;
    } catch (error) {
      this.#say(explain(error), true);
      return false;
    }
  }

  #showVersions() {
    $("versions").replaceChildren(
      ...this.#versions.map((version) => {
        const button = document.createElement("button");
        const name = document.createElement("strong");
        const detail = document.createElement("span");
        name.textContent = version.message;
        detail.textContent = byline(version);
        button.append(name, detail);
        button.dataset.id = version.id;
        button.onclick = () => {
          this.#say("");
          this.#select(version);
        };
        const item = document.createElement("li");
        item.append(button);
        return item;
      }),
    );
    $("more-versions").hidden = true;
    this.#mark();
  }

  #mark() {
    for (const button of $("versions").querySelectorAll<HTMLElement>("button")) {
      button.ariaCurrent = String(button.dataset.id === this.#selected?.id);
    }
    $("show-this").ariaPressed = String(!this.#withNow);
    $("show-now").ariaPressed = String(this.#withNow);
  }

  #compareWith(now: boolean) {
    this.#withNow = now;
    this.#select(this.#selected);
  }

  async #select(version: Version | undefined) {
    const request = ++this.#request;
    this.#selected = version;
    this.#mark();
    $("version").hidden = !version;
    $("comparison").replaceChildren();
    if (!version) return;
    $("version-name").textContent = version.message;
    $("version-detail").textContent = byline(version);
    const withNow = this.#withNow;
    try {
      const changes = await invoke<Change[]>("version_changes", { id: version.id, withNow });
      if (request !== this.#request) return;
      const files = changes.map((change, index) => fileChanges(version.id, withNow, change, index < OPEN_FILES));
      if (!files.length) files.push(paragraph(t(withNow ? "history.sameAsNow" : "history.noFiles")));
      $("comparison").replaceChildren(...files);
    } catch (error) {
      if (request === this.#request) this.#say(explain(error), true);
    }
  }

  async #restore() {
    const version = this.#selected;
    if (!version) return;
    await this.#busy(this.#history, async () => {
      const name = version.message;
      // The reason is in the window behind.
      if (!(await this.project.flush())) return this.#history.close();
      this.#say(t("history.restoring"));
      try {
        await this.project.pause();
        let inTheWay: string[] = [];
        const done = await this.#withAuthor(async (author) => {
          const values = { message: t("history.restoredMessage", { name }), before: t("history.beforeMessage", { name }) };
          inTheWay = await invoke<string[]>("restore_version", { id: version.id, author, ...values });
        });
        if (!done) return this.#say("");
        if (inTheWay.length) return this.#say(t("history.inTheWay", { files: inTheWay.join(", ") }), true);
        this.#withNow = false;
        await this.#reload();
        this.#say(t("history.restored"));
      } catch (error) {
        this.#say(error === "no_changes" ? t("history.sameAsNow") : explain(error), error !== "no_changes");
      } finally {
        await this.project.replaced();
      }
    });
  }

  /** Runs `work`, asking who the user is only if Git does not know. False if the user gives up. */
  async #withAuthor(work: (author: Author | null) => Promise<unknown>) {
    for (let author: Author | null = null; ; ) {
      try {
        await work(author);
        return true;
      } catch (error) {
        if (error !== "no_author") throw error;
        author = await this.#askAuthor();
        if (!author) return false;
      }
    }
  }

  #askAuthor() {
    return new Promise<Author | null>((resolve) => {
      let author: Author | null = null;
      $("author-form").onsubmit = (event) => {
        event.preventDefault();
        author = { name: $<HTMLInputElement>("author-name").value, email: $<HTMLInputElement>("author-email").value };
        this.#author.close();
      };
      this.#author.onclose = () => {
        document.body.inert = true;
        resolve(author);
      };
      // The question comes in the middle of an operation that blocks the window.
      document.body.inert = false;
      this.#author.showModal();
    });
  }

  /** Nothing can be clicked, not even Esc, until the operation ends. */
  async #busy(dialog: HTMLDialogElement, work: () => Promise<void>) {
    if (document.body.inert) return;
    const focused = document.activeElement as HTMLElement | null;
    const stay = (event: Event) => event.preventDefault();
    dialog.addEventListener("cancel", stay);
    dialog.ariaBusy = "true";
    // An open dialog does not follow the inert body.
    dialog.inert = true;
    try {
      await this.project.blocking(work);
    } finally {
      dialog.removeEventListener("cancel", stay);
      dialog.ariaBusy = "false";
      dialog.inert = false;
      if (dialog.open) focused?.focus();
    }
  }

  #say(text: string, problem = false) {
    $("history-status").textContent = text;
    $("history-status").classList.toggle("problem", problem);
  }
}

function byline({ author, mine, date }: Version) {
  return `${mine ? t("history.you") : author}, ${dates.format(new Date(date))}`;
}

function describe({ path, old, kind }: Change) {
  return t(`change.${kind}` as Key, { file: path, old: old ?? "" });
}

function listItem(text: string) {
  const item = document.createElement("li");
  item.textContent = text;
  return item;
}

function paragraph(text: string) {
  const element = document.createElement("p");
  element.textContent = text;
  return element;
}

function fileChanges(id: string, withNow: boolean, change: Change, open: boolean): HTMLElement {
  const details = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = describe(change);
  details.append(summary);
  let asked = false;
  details.ontoggle = async () => {
    if (!details.open || asked) return;
    asked = true;
    try {
      details.append(...show(await invoke<Comparison>("compare_file", { id, withNow, change })));
    } catch (error) {
      details.append(paragraph(explain(error)));
    }
  };
  details.open = open;
  return details;
}

function show({ binary, cut, pieces }: Comparison): HTMLElement[] {
  if (binary) return [paragraph(t("change.binary"))];
  if (!pieces.length) return [paragraph(t("change.noText"))];
  const text = document.createElement("div");
  text.className = "text";
  for (const piece of pieces) {
    if (piece === "gap") text.append(document.createElement("hr"));
    else if ("same" in piece) text.append(piece.same);
    else {
      const element = document.createElement("removed" in piece ? "del" : "ins");
      element.textContent = "removed" in piece ? piece.removed : piece.added;
      text.append(element);
    }
  }
  return cut ? [text, paragraph(t("change.cut"))] : [text];
}
