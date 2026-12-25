import { invoke } from "@tauri-apps/api/core";
import { explain, language, t } from "./i18n";
import { $, busy } from "./window";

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

/** The panel that writes a new project from a template, and opens it. */
export class NewProject {
  #dialog = $<HTMLDialogElement>("new-project");
  #name = $<HTMLInputElement>("new-project-name");
  #language = $<HTMLSelectElement>("new-project-language");
  #confirm = $("new-project-confirm");

  constructor(private project: Project) {
    this.#language.value = language;
    for (const button of document.querySelectorAll<HTMLElement>("[data-new-project]")) {
      button.onclick = () => {
        button.closest("dialog")?.close();
        this.#open();
      };
    }
    this.#name.oninput = () => this.#clear();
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
    this.#dialog.showModal();
    this.#name.focus();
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
    const template = $("new-project-template").querySelector<HTMLInputElement>("input:checked")!.value;
    const values = { template, language: this.#language.value, name: this.#name.value.trim(), interface: language };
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
    if (problem) return this.#explain(problem);
    if (!opened) return;
    this.#name.value = "";
    await this.project.open("main.tex");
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
