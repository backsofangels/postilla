import { invoke } from "@tauri-apps/api/core";
import { type Key, language, t } from "./i18n";
import { $, busy } from "./window";

interface Found {
  name: string;
  place: string;
}

interface Project {
  flush: () => Promise<boolean>;
  /** False if the user goes back to a comment not sent yet. */
  leaveComments: () => Promise<boolean>;
  changing: (work: () => Promise<void>) => Promise<boolean>;
  /** The folder on disk is already the new one. */
  opened: (name: string) => void;
  say: (text: string) => void;
}

/** The panel that downloads a project shared by someone else, and opens it. */
export class Shared {
  #dialog = $<HTMLDialogElement>("shared");
  #address = $<HTMLInputElement>("shared-address");
  #name = $<HTMLInputElement>("shared-name");
  /** The last name proposed: another one in the field is the user's. */
  #proposed = "";
  #place = "";

  constructor(private project: Project) {
    for (const button of document.querySelectorAll<HTMLElement>("[data-open-shared]")) {
      button.onclick = () => this.#open(button.textContent!);
    }
    this.#address.oninput = (event) => this.#typed((event as InputEvent).inputType === "insertFromPaste");
    this.#name.oninput = () => this.#clear();
    $("shared-choose").onclick = () => this.#choose();
    $("shared-form").onsubmit = (event) => {
      event.preventDefault();
      this.#run();
    };
    $("shared-stop").onclick = () => invoke("stop_shared");
  }

  async #open(title: string) {
    // The reason is in the window behind.
    if (!(await this.project.flush())) return;
    $("shared-title").textContent = title;
    this.#clear();
    // Without a folder the download explains what is wrong.
    $("shared-folder").textContent = await invoke<string>("shared_folder").catch(() => "");
    this.#dialog.showModal();
    this.#address.focus();
    this.#address.select();
  }

  async #typed(pasted: boolean) {
    this.#clear();
    const address = this.#address.value;
    let found: Found | undefined;
    let problem: unknown;
    try {
      found = await invoke<Found>("shared_name", { address });
    } catch (error) {
      problem = error;
    }
    // A later text has its own answer.
    if (address !== this.#address.value) return;
    this.#show(found);
    // Whoever is typing has not finished yet.
    if (problem && pasted && address.trim()) this.#explain(problem);
  }

  #show(found?: Found) {
    $("shared-hint").hidden = !!found;
    $("shared-details").hidden = !found;
    $("shared-place").textContent = found ? t("shared.recognized", { place: found.place }) : "";
    if (!found) return;
    if (!this.#name.value.trim() || this.#name.value === this.#proposed) this.#name.value = found.name;
    this.#proposed = found.name;
    this.#place = found.place;
  }

  async #choose() {
    let problem: unknown;
    await busy(this.#dialog, async () => {
      try {
        const folder = await invoke<string | null>("choose_shared_folder");
        if (folder === null) return;
        $("shared-folder").textContent = folder;
        this.#clear();
      } catch (error) {
        problem = error;
      }
    });
    if (problem) this.#explain(problem);
    else $("shared-choose").focus();
  }

  async #run() {
    let opened: boolean | undefined;
    let problem: unknown;
    const address = this.#address.value;
    this.#clear();
    const work = async () => {
      try {
        this.#show(await invoke<Found>("shared_name", { address }));
        if (!(await this.project.leaveComments())) return this.#dialog.close();
        await this.project.changing(async () => {
          $("shared-running").hidden = false;
          $("shared-stop").focus();
          $("shared-status").textContent = t("shared.running", { place: this.#place });
          const name = await invoke<string>("open_shared", { address, name: this.#name.value.trim(), language });
          this.project.opened(name);
          opened = true;
        });
        // Also when the open text cannot be saved: the reason is in the window behind.
        this.#dialog.close();
      } catch (error) {
        problem = error;
      } finally {
        $("shared-running").hidden = true;
        $("shared-status").textContent = "";
      }
    };
    await busy(this.#dialog, work, $("shared-content"));
    // Only now: what is inert is not announced, and `busy` moves the focus.
    if (problem) return this.#explain(problem);
    if (!opened) return;
    this.#address.value = this.#name.value = "";
    this.#show();
    ($("files").querySelector<HTMLElement>("button, summary") ?? $("new-file")).focus();
    this.project.say(t("status.opened"));
  }

  #clear() {
    $("shared-problem").textContent = "";
    this.#address.ariaInvalid = this.#name.ariaInvalid = null;
  }

  #explain(error: unknown) {
    const [key, id] = problemOf(error, this.#address.value);
    $("shared-problem").textContent = t(key, { name: this.#name.value.trim(), place: this.#place });
    $("shared-problem").classList.toggle("problem", key !== "shared.stopped");
    const target = $(id);
    target.focus();
    if (target instanceof HTMLInputElement) {
      target.ariaInvalid = "true";
      target.select();
    }
  }
}

/** Addresses that work only with a key prepared on the computer, even inside a copied command. */
export const needsKey = (address: string) =>
  /^(ssh:\/\/|[^\s\/:]+@[^\s:]+:)/i.test(address.trim().replace(/^git\s+clone\s+/i, ""));

/** What to say about an error code, and the element that gets the focus: a field is the one to correct. */
export function problemOf(error: unknown, address: string): [Key, string] {
  switch (error) {
    case "bad_address":
      return ["shared.badAddress", "shared-address"];
    case "no_access":
      return [needsKey(address) ? "shared.noAccessKey" : "shared.noAccess", "shared-address"];
    case "exists":
      return ["shared.exists", "shared-name"];
    case "bad_name":
      return ["error.bad_name", "shared-name"];
    case "offline":
      return ["shared.offline", "shared-confirm"];
    case "untrusted":
      return ["error.untrusted", "shared-confirm"];
    case "io":
    case "in_use":
    case "missing":
      return ["shared.notWritten", "shared-choose"];
    // Of the downloaded project, or of a history around the chosen folder.
    case "unsafe_settings":
      return ["shared.unsafe", "shared-choose"];
    case "old_git":
      return ["shared.oldGit", "shared-close"];
    case "no_git":
      return ["shared.noGit", "shared-close"];
    case "stopped":
      return ["shared.stopped", "shared-close"];
    case "no_counterpart":
      return ["shared.noMain", "shared-close"];
    default:
      return ["shared.failed", "shared-confirm"];
  }
}
