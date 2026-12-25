import { invoke } from "@tauri-apps/api/core";
import { type Access, accessFor, type Account, allAccounts, askAccount, offerAccess } from "./account";
import { GITHUB, GITLAB, needsKey, placeOf, serverOf } from "./address";
import { type Key, language, t } from "./i18n";
import { offerPrograms } from "./programs";
import { Projects } from "./projects";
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
  #accounts: Account[] = [];
  /** What the button of the account is for, and what goes on after it. */
  #access: Access | undefined;
  #afterAccess = () => {};
  #projects = new Projects({
    choose: (address) => this.#pick(address),
    signIn: (server) => this.#offer(server === undefined ? undefined : { server }, () => this.#typed(false, 0)),
  });

  constructor(private project: Project) {
    for (const button of document.querySelectorAll<HTMLElement>("[data-open-shared]")) {
      button.onclick = () => this.#open(button.textContent!);
    }
    this.#address.oninput = (event) => this.#typed((event as InputEvent).inputType === "insertFromPaste");
    this.#address.onkeydown = (event) => {
      // The list is in view: there is nothing to send.
      if (event.key !== "Enter" || !$("shared-confirm").hidden) return;
      event.preventDefault();
      this.#projects.first?.focus();
    };
    this.#name.oninput = () => this.#clear();
    $("shared-back").onclick = () => {
      this.#address.value = "";
      this.#address.focus();
      this.#typed(false, 0);
    };
    $("shared-access").onclick = () => this.#enter();
    $("open-account").onclick = () => this.#openAccounts();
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
    await this.#readAccounts();
    this.#dialog.showModal();
    this.#address.focus();
    this.#address.select();
    await this.#typed(false, 0);
  }

  async #readAccounts() {
    this.#accounts = await allAccounts();
    const signedIn = this.#accounts.length > 0;
    $("shared-label").textContent = t(signedIn ? "shared.search" : "shared.address");
    $("shared-accounts").textContent =
      this.#accounts.map(({ server, user }) => `${placeOf(server)}: ${user}`).join(", ") || t("shared.findMine");
    $("open-account").textContent = t(signedIn ? "account.open" : "account.signIn");
  }

  /** The user can also sign out there, or change account and then close. */
  async #openAccounts() {
    const account = await askAccount();
    await this.#readAccounts();
    if (account) this.#address.focus();
    await this.#typed(false, 0);
  }

  async #enter() {
    const access = this.#access;
    if (!access) return;
    const account = await askAccount(access.server, !!access.user);
    await this.#readAccounts();
    if (account) this.#afterAccess();
  }

  async #pick(address: string) {
    this.#address.value = address;
    await this.#typed(false);
    if (this.#address.value === address) $("shared-confirm").focus();
  }

  /** An address leads to its project. With an account, any other text searches the projects of the user. */
  async #typed(pasted: boolean, delay?: number) {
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
    if (found) return;
    if (this.#accounts.length) this.#projects.search(this.#accounts.map(({ server }) => server), delay);
    // Whoever is typing has not finished yet.
    else if (problem && pasted && address.trim()) this.#explain(problem);
  }

  #show(found?: Found) {
    const signedIn = this.#accounts.length > 0;
    this.#projects.hide();
    $("shared-hint").hidden = !!found || signedIn;
    $("shared-back").hidden = !found || !signedIn;
    $("shared-confirm").hidden = !found && signedIn;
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
    let access: Access | undefined;
    const address = this.#address.value;
    const server = serverOf(address);
    this.#clear();
    const work = async () => {
      try {
        this.#show(await invoke<Found>("shared_name", { address }));
        if (!(await this.project.leaveComments())) return this.#dialog.close();
        await this.project.changing(async () => {
          // Where Postilla has the account, no other window appears.
          $("shared-sign-in").hidden = [GITHUB, GITLAB, ...this.#accounts.map((it) => it.server)].includes(server);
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
        access = await accessFor(error, address);
      } finally {
        $("shared-running").hidden = true;
        $("shared-status").textContent = "";
      }
    };
    await busy(this.#dialog, work, $("shared-content"));
    // Only now: what is inert is not announced, and `busy` moves the focus.
    if (problem) {
      // Afterwards Postilla tries again by itself.
      this.#offer(access, () => this.#run());
      this.#explain(problem);
      offerPrograms(problem);
      return;
    }
    if (!opened) return;
    this.#address.value = this.#name.value = "";
    this.#show();
    ($("files").querySelector<HTMLElement>("button, summary") ?? $("new-file")).focus();
    this.project.say(t("status.opened"));
  }

  #offer(access: Access | undefined, then: () => void) {
    this.#access = access;
    this.#afterAccess = then;
    offerAccess($("shared-access"), access);
    // One main button at a time.
    $("shared-confirm").classList.toggle("primary", !access || !!access.user);
  }

  #clear() {
    this.#offer(undefined, () => {});
    $("shared-problem").textContent = "";
    this.#address.ariaInvalid = this.#name.ariaInvalid = null;
  }

  #explain(error: unknown) {
    const access = this.#access;
    const [key, id] = problemOf(error, this.#address.value, access);
    const place = access ? placeOf(access.server) : this.#place;
    $("shared-problem").textContent = t(key, { name: this.#name.value.trim(), place, user: access?.user ?? "" });
    // The button stays in view in the smallest window. The values are still there.
    if (access) $("shared-details").hidden = true;
    $("shared-problem").classList.toggle("problem", key !== "shared.stopped");
    const target = $(id);
    target.focus();
    if (target instanceof HTMLInputElement) {
      target.ariaInvalid = "true";
      target.select();
    }
  }
}

/** What to say about an error code, and the element that gets the focus: a field is the one to correct. */
export function problemOf(error: unknown, address: string, access?: Access): [Key, string] {
  switch (error) {
    case "bad_address":
      return ["shared.badAddress", "shared-address"];
    case "sign_in_again":
      return ["error.sign_in_again", access ? "shared-access" : "shared-confirm"];
    case "no_access":
      if (access) return [access.user ? "shared.wrongAccount" : "shared.needsAccount", "shared-access"];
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
    case "broken_git":
      return ["error.broken_git", "shared-close"];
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
