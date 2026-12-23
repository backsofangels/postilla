import { invoke } from "@tauri-apps/api/core";
import { explain, t } from "./i18n";
import { $, blocking, busy } from "./window";

interface Project {
  /** The folder of the open file: where a new one probably goes. */
  folder: () => string;
  folders: () => string[];
  changing: (work: () => Promise<void>) => Promise<boolean>;
  showProblem: (error: unknown) => void;
  created: (path: string, isFolder: boolean) => Promise<void>;
  /** The item has another path, or none. */
  moved: (from: string, to: string | undefined) => Promise<void>;
  renamed: (from: string, to: string, isFolder: boolean) => void;
}

export const up = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf("/")));
export const nameOf = (path: string) => path.slice(path.lastIndexOf("/") + 1);

/** The dialogs that create, rename and delete files. */
export class Files {
  #create = $<HTMLDialogElement>("create");
  #item = $<HTMLDialogElement>("item");
  #folder = $<HTMLSelectElement>("create-folder");
  #isFolder = false;
  #path = "";
  #pathIsFolder = false;

  constructor(private project: Project) {
    $("new-file").onclick = () => this.#openCreate(false);
    $("new-folder").onclick = () => this.#openCreate(true);
    $("add-files").onclick = () => this.#add();
    $("create-form").onsubmit = (event) => {
      event.preventDefault();
      this.#save();
    };
    $("item-form").onsubmit = (event) => {
      event.preventDefault();
      this.#rename();
    };
    $("item-remove").onclick = () => this.#remove();
  }

  openItem(path: string, isFolder: boolean) {
    this.#path = path;
    this.#pathIsFolder = isFolder;
    const name = $<HTMLInputElement>("item-name");
    $("item-title").textContent = nameOf(path);
    $("item-problem").textContent = "";
    name.value = nameOf(path);
    this.#item.showModal();
    // The extension stays, unless the user wants to change it.
    const dot = isFolder ? -1 : name.value.lastIndexOf(".");
    name.focus();
    name.setSelectionRange(0, dot > 0 ? dot : name.value.length);
  }

  #openCreate(isFolder: boolean) {
    this.#isFolder = isFolder;
    $("create-title").textContent = t(isFolder ? "files.newFolder" : "files.newFile");
    $("create-problem").textContent = "";
    $("create-hint").hidden = isFolder;
    $<HTMLInputElement>("create-name").value = "";
    this.#folder.replaceChildren(
      new Option(t("files.projectFolder"), ""),
      ...this.project.folders().map((folder) => new Option(folder, folder)),
    );
    this.#folder.value = this.project.folder();
    this.#create.showModal();
    $("create-name").focus();
  }

  async #save() {
    const isFolder = this.#isFolder;
    const values = { folder: this.#folder.value, name: $<HTMLInputElement>("create-name").value, isFolder };
    let path = "";
    await this.#run(this.#create, "create-problem", async () => {
      path = await invoke<string>("create_item", values);
    });
    if (path) await this.project.created(path, isFolder);
  }

  async #add() {
    await blocking(async () => {
      try {
        await this.project.changing(async () => {
          await invoke("add_files", { folder: this.project.folder() });
        });
      } catch (error) {
        this.project.showProblem(error);
      }
    });
  }

  async #rename() {
    const from = this.#path;
    const isFolder = this.#pathIsFolder;
    const name = $<HTMLInputElement>("item-name").value;
    if (name === nameOf(from)) return this.#item.close();
    let to = "";
    await this.#run(this.#item, "item-problem", async () => {
      to = await invoke<string>("rename_item", { path: from, name });
      await this.project.moved(from, to);
    });
    if (to) this.project.renamed(from, to, isFolder);
  }

  async #remove() {
    const path = this.#path;
    await this.#run(this.#item, "item-problem", async () => {
      const question = t(this.#pathIsFolder ? "files.removeFolderQuestion" : "files.removeQuestion", { file: path });
      const sure = await invoke<boolean>("confirm", { question, yes: t("files.remove"), no: t("files.keep") });
      if (!sure) return false;
      await invoke("remove_item", { path });
      await this.project.moved(path, undefined);
    });
  }

  /** Closes the dialog when `work` succeeds, otherwise explains what is wrong inside it. */
  async #run(dialog: HTMLDialogElement, problem: string, work: () => Promise<void | false>) {
    await busy(dialog, async () => {
      try {
        let done: void | false;
        const ran = await this.project.changing(async () => {
          done = await work();
        });
        // If the open text cannot be saved, the reason is in the window behind.
        if (!ran || done! !== false) dialog.close();
      } catch (error) {
        $(problem).textContent = explain(error);
      }
    });
  }
}
