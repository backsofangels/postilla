import { invoke } from "@tauri-apps/api/core";
import { allAccounts, askAccount } from "./account";
import { placeOf } from "./address";
import { explain, language, t } from "./i18n";
import { checkPrograms } from "./programs";
import { $, busy, visible } from "./window";

/** What belongs to this computer, not to a project. */
export class Settings {
  #dialog = $<HTMLDialogElement>("settings");
  #lualatex = $<HTMLInputElement>("settings-lualatex");

  /** `recompile` also runs with no project open. */
  constructor(private recompile: () => void) {
    for (const button of document.querySelectorAll<HTMLElement>("[data-open-settings]")) {
      button.onclick = () => this.open();
    }
    this.#lualatex.onchange = () => this.#setLualatex(this.#lualatex.checked);
    $("settings-account").onclick = async () => {
      await askAccount();
      // Also without a new account: the user may have signed out.
      await this.#readAccounts();
    };
  }

  /** Not over another question. */
  async open() {
    const taken = () => document.body.inert || !!document.querySelector("dialog:modal");
    if (taken()) return;
    const allowed = await invoke<boolean>("lualatex_allowed").catch(() => false);
    if (taken()) return;
    this.#lualatex.checked = allowed;
    $("settings-problem").textContent = "";
    this.#dialog.showModal();
    checkPrograms();
    await this.#readAccounts();
  }

  async #readAccounts() {
    const accounts = await allAccounts();
    $("settings-accounts").textContent =
      accounts.map(({ server, user }) => `${placeOf(server)}: ${visible(user)}`).join(", ") || t("account.none");
  }

  /** It is Rust that keeps LuaLaTeX from running: the box shows what it says. */
  async #setLualatex(allow: boolean) {
    let problem = "";
    await busy(this.#dialog, async () => {
      try {
        this.#lualatex.checked = await invoke<boolean>("set_lualatex", { allow, language });
      } catch (error) {
        this.#lualatex.checked = !allow;
        problem = explain(error);
      }
    });
    $("settings-problem").textContent = problem;
    this.recompile();
  }
}
