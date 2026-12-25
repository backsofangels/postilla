import { invoke } from "@tauri-apps/api/core";
import { type Account, allAccounts, askAccount } from "./account";
import { GITHUB, GITLAB, placeOf, serverOf } from "./address";
import { withAuthor } from "./author";
import { explain, type Key, language, t } from "./i18n";
import { offerPrograms } from "./programs";
import { reason, type Synced } from "./sync";
import { fileList, type Status } from "./versions";
import { $, busy, visible } from "./window";

interface Project {
  name: () => string;
  flush: () => Promise<boolean>;
  changing: (work: () => Promise<void>) => Promise<boolean>;
  /** The project is now on `place`. */
  invite: (place: string) => void;
  sync: () => void;
}

/** In the list of the places, next to the addresses of the services. */
const OTHER_GITLAB = "gitlab";
const OTHER_SERVER = "server";

/** The panel that puts online a project that is only on this computer. */
export class Share {
  #dialog = $<HTMLDialogElement>("share");
  #where = $<HTMLSelectElement>("share-where");
  #name = $<HTMLInputElement>("share-name");
  #address = $<HTMLInputElement>("share-address");
  #accounts: Account[] = [];
  /** The last name proposed: another one in the field is the user's. */
  #proposed = "";
  /** The project is already shared: the button leads to the panel that sends the rest. */
  #ready = false;

  constructor(private project: Project) {
    $("open-share").onclick = () => this.open();
    this.#where.onchange = () => this.#showWhere();
    this.#name.oninput = this.#address.oninput = () => this.#clear();
    $("share-form").onsubmit = (event) => {
      event.preventDefault();
      if (!this.#ready) return void this.#run();
      this.#dialog.close();
      this.project.sync();
    };
    $("share-stop").onclick = () => invoke("stop_sync");
  }

  /** What was written is about the project before. */
  reset() {
    this.#name.value = this.#proposed = this.#address.value = "";
  }

  async open() {
    // The reason is in the window behind.
    if (!(await this.project.flush())) return;
    this.#clear();
    this.#ready = false;
    $("share-confirm").textContent = t("share.open");
    $("share-confirm").hidden = $("share-fields").hidden = false;
    await this.#readAccounts();
    const name = suggestedName(this.project.name());
    if (!this.#name.value || this.#name.value === this.#proposed) this.#name.value = name;
    this.#proposed = name;
    let problem = "";
    try {
      const { changes } = await invoke<Status>("versions_status");
      $("share-new").hidden = !changes.length;
      $("share-new-title").textContent = t("share.new", { n: String(changes.length) });
      $("share-files").replaceChildren(...fileList(changes));
    } catch (error) {
      if (offerPrograms(error)) return;
      problem = explain(error);
    }
    this.#dialog.showModal();
    this.#where.focus();
    if (!problem) return;
    $("share-fields").hidden = $("share-confirm").hidden = true;
    this.#say(problem);
    $("share-close").focus();
  }

  /** The place chosen before stays, if it is still in the list. */
  async #readAccounts(chosen = this.#where.value) {
    this.#accounts = await allAccounts();
    const missing = [GITHUB, GITLAB].filter((server) => !this.#accounts.some((account) => account.server === server));
    this.#where.replaceChildren(
      ...this.#accounts.map(({ server, user }) => new Option(t("share.account", { place: placeOf(server), user: visible(user) }), server)),
      ...missing.map((server) => new Option(t("share.newAccount", { place: placeOf(server) }), server)),
      new Option(t("account.other"), OTHER_GITLAB),
      new Option(t("share.server"), OTHER_SERVER),
    );
    if ([...this.#where.options].some(({ value }) => value === chosen)) this.#where.value = chosen;
    this.#showWhere();
  }

  #showWhere() {
    const server = this.#where.value === OTHER_SERVER;
    $("share-explain").textContent = t(server ? "share.explainServer" : "share.explain");
    $("share-where-hint").textContent = t(server ? "share.hintServer" : "share.hintOnline");
    $("share-online").hidden = server;
    $("share-server").hidden = !server;
    this.#clear();
  }

  /** Asks for the account only now, and only if there is none. */
  async #signIn(server: string) {
    const account = await askAccount(server);
    // The address of another server stays the place, also when it has an account.
    await this.#readAccounts(this.#where.value === OTHER_SERVER ? undefined : account?.server);
    if (!account) $("share-confirm").focus();
    return !!account;
  }

  async #run(): Promise<void> {
    this.#clear();
    $("share-fields").hidden = false;
    const linked = this.#where.value === OTHER_SERVER;
    const name = this.#name.value.trim();
    const address = this.#address.value.trim();
    if (!linked && !name) return this.#explain("no_name");
    if (this.#where.value === OTHER_GITLAB) {
      if (!(await this.#signIn(""))) return;
    } else if (!linked && !this.#accounts.some(({ server }) => server === this.#where.value)) {
      if (!(await this.#signIn(this.#where.value))) return;
    }
    const server = this.#where.value;
    const words = { message: t("share.versionMessage"), joined: t("sync.joinedMessage") };
    let result: Synced | undefined;
    let problem: unknown;
    const work = async () => {
      $("share-running").hidden = false;
      $("share-sign-in").hidden = !linked;
      $("share-stop").focus();
      $("share-status").textContent = t("share.running");
      try {
        const done = await this.project.changing(async () => {
          await withAuthor(async (author) => {
            result = linked
              ? await invoke<Synced>("link_project", { address, ...words, author, interface: language })
              : await invoke<Synced>("share_project", { server, name, ...words, author, interface: language });
          });
        });
        // The reason is in the window behind.
        if (!done) this.#dialog.close();
      } catch (error) {
        problem = error;
      } finally {
        $("share-running").hidden = true;
        $("share-status").textContent = "";
      }
    };
    await busy(this.#dialog, work, $("share-content"));
    if (problem === "sign_in_again") {
      if (await this.#signIn(linked ? serverOf(address) : server)) return this.#run();
      return;
    }
    if (problem) {
      this.#explain(problem);
      offerPrograms(problem);
      return;
    }
    if (!result) return;
    const place = placeOf(linked ? serverOf(address) : server);
    if (result.problem) {
      this.#leadToSync();
      return this.#say(`${t("share.notSent", { place })} ${reason(result.problem, place)}`);
    }
    this.#dialog.close();
    this.reset();
    this.project.invite(place);
  }

  #leadToSync() {
    this.#ready = true;
    $("share-fields").hidden = true;
    $("share-confirm").textContent = t("sync.open");
    $("share-confirm").focus();
  }

  #clear() {
    this.#say("");
    this.#name.ariaInvalid = this.#address.ariaInvalid = null;
  }

  #explain(error: unknown) {
    const linked = this.#where.value === OTHER_SERVER;
    const { key, focus, file = "", hide } = shareProblem(error, linked);
    const place = placeOf(linked ? serverOf(this.#address.value) : this.#where.value);
    if (hide) $("share-fields").hidden = true;
    if (hide === "all") $("share-confirm").hidden = true;
    if (error === "already_shared") this.#leadToSync();
    this.#say(t(key, { place, name: this.#name.value.trim(), file }), error !== "stopped");
    const target = $(focus);
    target.focus();
    if (target instanceof HTMLInputElement) target.ariaInvalid = "true";
    if (error === "name_taken") this.#name.select();
    // Otherwise the message is below the edge of the smallest window.
    $("share-confirm").scrollIntoView({ block: "nearest" });
  }

  #say(text: string, problem = true) {
    $("share-problem").textContent = text;
    $("share-problem").classList.toggle("problem", problem);
  }
}

/** A name that both services accept, from the one of a folder. Empty if nothing is left. */
export const suggestedName = (folder: string) =>
  folder
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/[^a-z0-9._-]+/gi, "-")
    .slice(0, 100)
    .replace(/(\.(git|atom))+$/i, "")
    .replace(/^[^a-z0-9]+|[^a-z0-9]+$/gi, "");

interface ShareProblem {
  key: Key;
  focus: string;
  file?: string;
  /** What is no longer of any use. */
  hide?: "fields" | "all";
}

/** What to say about an error code. `linked`: the project goes to an address, not to an account. */
export function shareProblem(error: unknown, linked: boolean): ShareProblem {
  if (typeof error === "object" && error && "too_heavy" in error) {
    return { key: "share.tooHeavy", focus: linked ? "share-address" : "share-where", file: String(error.too_heavy) };
  }
  switch (error) {
    case "no_name":
      return { key: "share.noName", focus: "share-name" };
    case "bad_name":
      return { key: "share.badName", focus: "share-name" };
    case "name_taken":
      return { key: "share.exists", focus: "share-name" };
    case "no_access":
      return linked
        ? { key: "share.noAccess", focus: "share-address" }
        : { key: "share.notAllowed", focus: "share-where" };
    case "inside_another":
      return { key: "share.inside", focus: "share-close", hide: "all" };
    case "unclear":
      return { key: "share.unclear", focus: "share-close", hide: "all" };
    case "already_shared":
      return { key: "share.already", focus: "share-confirm", hide: "fields" };
    case "no_changes":
      return { key: "share.empty", focus: "share-close", hide: "fields" };
    case "not_empty":
      return { key: "share.notEmpty", focus: "share-address" };
    case "bad_address":
      return { key: "share.badAddress", focus: "share-address" };
    case "insecure":
    case "untrusted":
      return { key: `error.${error}`, focus: linked ? "share-address" : "share-where" };
    case "offline":
      return { key: "account.offline", focus: "share-confirm" };
    case "too_many":
      return { key: "account.tooMany", focus: "share-confirm" };
    case "stopped":
      return { key: "share.stopped", focus: "share-close" };
    default:
      return { key: "share.failed", focus: "share-confirm" };
  }
}
