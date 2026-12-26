import { invoke } from "@tauri-apps/api/core";
import { explain, language, t } from "./i18n";
import { $, busy, element } from "./window";

interface Project {
  flush: () => Promise<boolean>;
  /** False if the user goes back to a comment not sent yet. */
  leaveComments: () => Promise<boolean>;
  changing: (work: () => Promise<void>) => Promise<boolean>;
  /** The folder on disk is already the new one. */
  opened: (name: string) => void;
  open: (path: string) => Promise<void>;
  say: (text: string) => void;
}

interface Entry {
  name: string;
  path: string;
  folder: boolean;
}

/** The file to open in a project made from a personal template. */
export function mainDocument(entries: Entry[]): string | undefined {
  const texts = entries.filter((entry) => !entry.folder && /\.tex$/i.test(entry.name));
  return (texts.find((entry) => entry.name === "main.tex") ?? texts[0])?.path;
}

/** The panels that save a personal template and write a new project from a template. */
export class NewProject {
  #dialog = $<HTMLDialogElement>("new-project");
  #name = $<HTMLInputElement>("new-project-name");
  #language = $<HTMLSelectElement>("new-project-language");
  #confirm = $("new-project-confirm");
  #templates = $("new-project-template");
  #saving = $<HTMLDialogElement>("template");
  #templateName = $<HTMLInputElement>("template-name");

  constructor(private project: Project) {
    this.#language.value = language;
    for (const button of document.querySelectorAll<HTMLElement>("[data-new-project]")) {
      button.onclick = () => {
        button.closest("dialog")?.close();
        this.#open();
      };
    }
    this.#name.oninput = () => this.#clear();
    this.#templates.onchange = () => this.#showLanguage();
    $("save-template").onclick = () => this.#openSaving();
    this.#templateName.oninput = () => this.#clearSaving();
    $("template-form").onsubmit = (event) => {
      event.preventDefault();
      this.#save();
    };
    $("new-project-choose").onclick = () => this.#choose();
    $("new-project-form").onsubmit = (event) => {
      event.preventDefault();
      this.#run();
    };
  }

  async #open() {
    // The reason is in the window behind.
    if (!(await this.project.flush())) return;
    this.#clear();
    // Without a folder the creation explains what is wrong.
    $("new-project-folder").textContent = await invoke<string>("shared_folder").catch(() => "");
    await this.#list();
    this.#dialog.showModal();
    this.#name.focus();
  }

  /** The personal templates, after the built-in ones. */
  async #list() {
    let names: string[] = [];
    try {
      names = await invoke<string[]>("list_templates");
    } catch (error) {
      this.#explain(error);
    }
    const chosen = this.#checked()?.dataset.custom;
    for (const row of this.#templates.querySelectorAll(".heading")) row.remove();
    for (const name of names) {
      const input = element("input");
      input.type = "radio";
      input.name = "template";
      // No value of its own: a template may be called like a built-in one.
      input.dataset.custom = name;
      input.checked = name === chosen;
      const label = element("label", "", "check");
      label.append(input, element("span", name));
      const remove = element("button", t("template.remove"));
      remove.type = "button";
      remove.ariaLabel = t("template.removeNamed", { name });
      remove.onclick = () => this.#remove(name);
      const row = element("div", "", "heading");
      row.append(label, remove);
      this.#templates.append(row);
    }
    if (!this.#checked()) this.#templates.querySelector("input")!.checked = true;
    this.#showLanguage();
  }

  #checked() {
    return this.#templates.querySelector<HTMLInputElement>("input:checked");
  }

  /** A personal template is already written in its language. */
  #showLanguage() {
    const personal = this.#checked()?.dataset.custom !== undefined;
    this.#language.hidden = personal;
    for (const label of this.#language.labels) label.hidden = personal;
  }

  async #remove(name: string) {
    let removed = false;
    let problem: unknown;
    this.#clear();
    await busy(this.#dialog, async () => {
      try {
        removed = await invoke<boolean>("remove_template", { name, interface: language });
        if (removed) await this.#list();
      } catch (error) {
        problem = error;
      }
    });
    if (problem) return this.#explain(problem);
    // The button that had the focus is gone.
    if (removed) this.#checked()!.focus();
  }

  async #openSaving() {
    if (!(await this.project.flush())) return;
    this.#clearSaving();
    this.#templateName.value = "";
    this.#saving.showModal();
    this.#templateName.focus();
  }

  async #save() {
    let saved = false;
    let problem: unknown;
    const name = this.#templateName.value.trim();
    this.#clearSaving();
    await busy(this.#saving, async () => {
      try {
        await invoke("save_template", { name });
        saved = true;
        this.#saving.close();
      } catch (error) {
        problem = error;
      }
    });
    // Only now: what is inert is not announced.
    if (saved) return this.project.say(t("template.saved"));
    if (!problem) return;
    // "too_big" already means a file that cannot be opened.
    $("template-problem").textContent = explain(problem === "too_big" ? "template_too_big" : problem);
    if (problem !== "bad_name" && problem !== "exists") return;
    this.#templateName.ariaInvalid = "true";
    this.#templateName.focus();
    this.#templateName.select();
  }

  #clearSaving() {
    $("template-problem").textContent = "";
    this.#templateName.ariaInvalid = null;
  }

  async #choose() {
    let problem: unknown;
    await busy(this.#dialog, async () => {
      try {
        const folder = await invoke<string | null>("choose_shared_folder");
        if (folder === null) return;
        $("new-project-folder").textContent = folder;
        this.#clear();
      } catch (error) {
        problem = error;
      }
    });
    if (problem) this.#explain(problem);
    else $("new-project-choose").focus();
  }

  async #run() {
    let opened = false;
    let problem: unknown;
    const input = this.#checked()!;
    const custom = input.dataset.custom ?? null;
    // With `custom`, Rust ignores the template.
    const template = custom === null ? input.value : "article";
    const values = { template, language: this.#language.value, name: this.#name.value.trim(), interface: language, custom };
    this.#clear();
    await busy(this.#dialog, async () => {
      try {
        if (!(await this.project.leaveComments())) return this.#dialog.close();
        await this.project.changing(async () => {
          this.#confirm.textContent = t("project.running");
          this.project.opened(await invoke<string>("create_project", values));
          opened = true;
        });
        // Also when the open text cannot be saved: the reason is in the window behind.
        this.#dialog.close();
      } catch (error) {
        problem = error;
      } finally {
        this.#confirm.textContent = t("project.confirm");
      }
    });
    // Only now: what is inert is not announced, and `busy` moves the focus.
    // The user said no to the question: nothing to explain.
    if (problem === "stopped") return this.#confirm.focus();
    if (problem) return this.#explain(problem === "too_big" && custom !== null ? "template_too_big" : problem);
    if (!opened) return;
    this.#name.value = "";
    // shortcut: only the first level is searched; search folders if a template keeps its text in one.
    // A list that cannot be read opens nothing: the project exists, and the file list shows the problem.
    let main = custom === null ? "main.tex" : mainDocument(await invoke<Entry[]>("list_folder", { path: "" }).catch(() => []));
    // The first file may be only a chapter.
    if (custom !== null && main) main = await invoke<string>("main_file", { path: main, shown: "" }).catch(() => main);
    if (main) await this.project.open(main);
    this.project.say(t("status.opened"));
  }

  #clear() {
    $("new-project-problem").textContent = "";
    this.#name.ariaInvalid = null;
  }

  #explain(error: unknown) {
    const message = $("new-project-problem");
    const wrongName = error === "bad_name" || error === "exists";
    message.textContent = explain(error);
    message.classList.add("problem");
    if (!wrongName) return $("new-project-choose").focus();
    this.#name.ariaInvalid = "true";
    this.#name.focus();
    this.#name.select();
  }
}
