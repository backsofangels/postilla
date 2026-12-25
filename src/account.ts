import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { GITHUB, GITLAB, needsKey, placeOf, serverOf } from "./address";
import { explain, type Key, language, t } from "./i18n";
import { $, busy, copy, element, visible } from "./window";

export interface Account {
  server: string;
  kind: "github" | "gitlab";
  user: string;
  /** False when the sign-in lasts only until the app closes. */
  remembered: boolean;
}

/** What the user can do about a server that does not let them in. */
export interface Access {
  server: string;
  /** Who is signed in now, when another account may help. */
  user?: string;
}

interface Code {
  code: string;
  page: string;
  minutes: number;
}

export const allAccounts = () => invoke<Account[]>("accounts").catch((): Account[] => []);

/** Whether people sign in to this server from Postilla. */
export async function hasAccounts(server: string, quiet = false) {
  if (server === GITHUB || server === GITLAB) return true;
  try {
    await invoke("sign_in_ways", { server, language, quiet });
    return true;
  } catch (error) {
    // A server nobody approved yet. Quiet: offer to sign in, the question comes then. Asked: the user said no.
    if (error === "stopped") return quiet;
    // Postilla never sends an account to a server without https, so there it is as if there were none.
    return !["service", "insecure", "bad_address"].includes(error as string);
  }
}

/** Nothing if an account does not help with this error. */
export async function accessFor(error: unknown, address: string): Promise<Access | undefined> {
  if ((error !== "no_access" && error !== "sign_in_again") || needsKey(address)) return undefined;
  const server = serverOf(address);
  if (error === "sign_in_again") return { server };
  const account = (await allAccounts()).find((account) => account.server === server);
  if (account) return { server, user: account.user };
  return (await hasAccounts(server, true)) ? { server } : undefined;
}

/** Shows or hides a button that leads to the account. */
export function offerAccess(button: HTMLElement, access?: Access) {
  button.hidden = !access;
  if (!access) return;
  button.textContent = access.user ? t("account.change") : t("account.signInTo", { place: placeOf(access.server) });
  button.classList.toggle("primary", !access.user);
}

let panel: SignIn | undefined;

/**
 * Asks the user to sign in to `server`: without one they choose it, and an empty one is a GitLab to write.
 * Null if the user gives up. Never inside `busy`, or the panel would be blocked too.
 */
export const askAccount = (server?: string, change = false) => (panel ??= new SignIn()).ask(server, change);

/** What to say when a sign-in fails. `again` is the button for the next try, `field` the text to correct. */
export function signInProblem(error: unknown, view: View): { key: Key; again?: Key; field?: string; calm?: boolean } {
  const field = view === "other" ? "account-host" : undefined;
  switch (error) {
    case "expired":
      return { key: "account.expired", again: "account.newCode", calm: true };
    case "denied":
      return { key: "account.refused", again: "account.newCode", calm: true };
    case "offline":
      return { key: "account.offline", again: "account.retry" };
    case "too_many":
      return { key: "account.tooMany", again: "account.retry" };
    case "untrusted":
    case "insecure":
      return { key: `error.${error}`, field };
    case "bad_key":
      return { key: "account.badKey", field: "account-key" };
    case "service":
    case "bad_address":
      if (field) return { key: "account.notGitlab", field };
  }
  return { key: "account.failed", again: "account.retry" };
}

type View = "list" | "other" | "code" | "key";

const VIEWS: Record<View, string> = {
  list: "account-list",
  other: "account-other",
  code: "account-code-view",
  key: "account-key-view",
};

/** The panel of the accounts, one step at a time. */
class SignIn {
  #dialog = $<HTMLDialogElement>("account");
  #host = $<HTMLInputElement>("account-host");
  #key = $<HTMLInputElement>("account-key");
  #view: View = "list";
  #server = "";
  #page = "";
  #minutes = 0;
  #change = false;
  #keyPageOpened = false;
  #result: Account | null = null;
  /** Grows with each step: the answers to an earlier one are ignored. */
  #step = 0;
  #again = () => {};
  /** Rust remembers one sign-in only: a late request must not take the place of a newer one. */
  #turn: Promise<unknown> = Promise.resolve();

  /** Tells whoever opened the panel that it is closed. */
  #finish = () => {};

  constructor() {
    this.#dialog.onclose = () => this.#finish();
    $("account-other").onsubmit = (event) => {
      event.preventDefault();
      this.#enter(this.#host.value.trim(), "other");
    };
    this.#host.oninput = this.#key.oninput = () => this.#clear();
    $("account-open").onclick = () => this.#openPage();
    $("account-key-open").onclick = () => this.#openKeyPage();
    $("account-key-view").onsubmit = (event) => {
      event.preventDefault();
      this.#sendKey();
    };
    $("account-again").onclick = () => this.#again();
    window.addEventListener("focus", () => {
      if (!this.#dialog.open || this.#view !== "key" || !this.#keyPageOpened) return;
      this.#key.focus();
      $("account-key-confirm").classList.add("primary");
      $("account-key-open").classList.remove("primary");
    });
  }

  ask(server: string | undefined, change: boolean) {
    if (this.#dialog.open) return Promise.resolve(null);
    const behind = document.querySelectorAll<HTMLElement>("dialog:modal");
    // Otherwise one Esc can close both panels.
    for (const dialog of behind) dialog.setAttribute("closedby", "none");
    this.#result = null;
    this.#change = change;
    return new Promise<Account | null>((resolve) => {
      this.#finish = () => {
        // The event of the last closing can come when the panel is open again.
        if (this.#dialog.open) return;
        this.#step++;
        this.#key.value = "";
        $("account-code").textContent = "";
        this.#ordered("stop_sign_in").catch(() => {});
        for (const dialog of behind) dialog.removeAttribute("closedby");
        this.#finish = () => {};
        resolve(this.#result);
      };
      this.#server = server ?? "";
      this.#show();
      $("account-title").textContent = server ? t("account.signInTo", { place: placeOf(server) }) : "";
      this.#dialog.showModal();
      if (server === undefined) this.#list();
      else if (server) this.#enter(server);
      else this.#other();
    });
  }

  /** Runs after the requests before it have their answer. */
  #ordered<T>(command: string, values?: Record<string, unknown>) {
    const run = this.#turn.then(() => invoke<T>(command, values));
    this.#turn = run.catch(() => {});
    return run;
  }

  /** Without a view there is only a message. */
  #show(view?: View) {
    for (const [name, id] of Object.entries(VIEWS)) $(id).hidden = name !== view;
    if (view) this.#view = view;
    const place = placeOf(this.#server);
    const signingIn = view === "code" || view === "key";
    $("account-switch").hidden = !signingIn || !this.#change;
    $("account-scope").hidden = $("account-no-account").hidden = !signingIn;
    $("account-scope").textContent = t(view === "key" ? "account.keyScope" : "account.scope", { place });
    const free = this.#server === GITHUB || this.#server === GITLAB;
    $("account-no-account").textContent = free ? t("account.noAccount", { place }) : t("account.noAccountHere");
    $("account-again").hidden = $("account-waiting").hidden = true;
    $("account-status").textContent = "";
    this.#clear();
  }

  #clear() {
    $("account-problem").textContent = "";
    this.#host.ariaInvalid = this.#key.ariaInvalid = null;
  }

  async #list(status = "") {
    const step = ++this.#step;
    const accounts = await allAccounts();
    if (step !== this.#step) return;
    this.#show("list");
    $("account-title").textContent = t("account.title");
    const servers = [...new Set([GITHUB, GITLAB, ...accounts.map(({ server }) => server)])];
    const rows = servers.map((server) => {
      const account = accounts.find((account) => account.server === server);
      if (!account) return row(placeOf(server), t("account.none"), "account.signIn", () => this.#enter(server));
      const state = t(account.remembered ? "account.as" : "account.until", { user: visible(account.user) });
      return row(placeOf(server), state, "account.signOut", () => this.#signOut(server));
    });
    rows.push(row(t("account.other"), t("account.otherWhy"), "account.signIn", () => this.#other()));
    $("account-services").replaceChildren(...rows);
    $("account-services").querySelector<HTMLElement>("[data-sign-in]")!.focus();
    $("account-status").textContent = status;
  }

  async #signOut(server: string) {
    const step = this.#step;
    if (this.#result?.server === server) this.#result = null;
    try {
      await invoke("sign_out", { server });
    } catch (error) {
      if (step === this.#step) this.#say(explain(error));
      return;
    }
    if (step === this.#step) await this.#list(t("account.signedOut", { place: placeOf(server) }));
  }

  #other() {
    this.#step++;
    this.#show("other");
    $("account-title").textContent = t("account.other");
    this.#host.focus();
  }

  /** Goes on with the only way this server has: the user does not have to know that there are two. */
  async #enter(server: string, view: View = "list") {
    const step = ++this.#step;
    this.#clear();
    this.#view = view;
    this.#again = () => this.#enter(server, view);
    try {
      const ways = await invoke<{ server: string; browser: boolean }>("sign_in_ways", { server, language });
      if (step !== this.#step) return;
      this.#server = ways.server;
      $("account-title").textContent = t("account.signInTo", { place: placeOf(ways.server) });
      if (ways.browser) await this.#code();
      else this.#keyView();
    } catch (error) {
      if (step !== this.#step) return;
      // The user said no in the question.
      if (error === "stopped") return view === "list" ? this.#dialog.close() : undefined;
      this.#server = serverOf(server);
      if (view === "list") $("account-title").textContent = t("account.signInTo", { place: placeOf(this.#server) });
      this.#fail(error);
    }
  }

  async #code() {
    const step = ++this.#step;
    this.#view = "code";
    this.#show();
    this.#again = () => this.#code();
    $("account-close").focus();
    const place = placeOf(this.#server);
    $("account-status").textContent = t("account.preparing", { place });
    try {
      const { code, page, minutes } = await this.#ordered<Code>("start_sign_in", { server: this.#server, language });
      if (step !== this.#step) return;
      this.#page = page.replace(/^https:\/\//, "");
      this.#minutes = minutes;
      this.#show("code");
      $("account-code").textContent = code;
      $("account-step-confirm").textContent = t("account.stepConfirm", { page: this.#page });
      $("account-open").textContent = t("account.openPage", { place });
      $("account-open").focus();
      $("account-waiting").hidden = false;
      $("account-status").textContent = t("account.waiting");
      // Already now: the user can open the browser without the button.
      const account = await invoke<Account>("finish_sign_in");
      if (step === this.#step) await this.#done(account);
    } catch (error) {
      if (step === this.#step) this.#fail(error);
    }
  }

  async #openPage() {
    const step = this.#step;
    this.#clear();
    const copied = await copy($("account-code").textContent!);
    const opened = await invoke("open_sign_in_page").then(() => true, () => false);
    if (step !== this.#step) return;
    const problems = [copied ? "" : t("account.notCopied"), opened ? "" : t("account.notOpened", { page: this.#page })];
    this.#say(problems.filter(Boolean).join(" "));
  }

  #keyView() {
    this.#step++;
    const place = placeOf(this.#server);
    this.#keyPageOpened = false;
    this.#show("key");
    $("account-key-open-step").textContent = t("account.keyOpen", { place });
    $("account-key-open").textContent = t("account.keyOpenPage", { place });
    $("account-key-create-step").textContent = t("account.keyCreate", { place });
    $("account-key-confirm").classList.remove("primary");
    $("account-key-open").classList.add("primary");
    $("account-key-open").focus();
  }

  async #openKeyPage() {
    const step = this.#step;
    this.#clear();
    this.#keyPageOpened = true;
    try {
      await invoke("open_key_page", { server: this.#server, language });
    } catch {
      if (step === this.#step) this.#say(t("account.notOpened", { page: this.#server.replace("https://", "") }));
    }
  }

  async #sendKey() {
    let account: Account | undefined;
    let problem: unknown;
    await busy(this.#dialog, async () => {
      // The key stays nowhere here, whatever the answer.
      const key = this.#key.value;
      this.#key.value = "";
      this.#clear();
      $("account-status").textContent = t("account.checking");
      try {
        account = await invoke<Account>("sign_in_with_key", { server: this.#server, key, language });
      } catch (error) {
        problem = error;
      }
      $("account-status").textContent = "";
    });
    if (account) return this.#done(account);
    if (!problem) return;
    this.#again = () => {
      this.#show("key");
      this.#key.focus();
    };
    this.#fail(problem);
  }

  async #done(account: Account) {
    this.#result = account;
    // The user is probably looking at the browser.
    getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => {});
    if (account.remembered) {
      this.#dialog.close();
      // The event waits until the window is in view again, and the user is in the browser.
      return this.#finish();
    }
    await this.#list(t("account.notRemembered"));
    $("account-close").focus();
  }

  #fail(error: unknown) {
    const { key, again, field, calm } = signInProblem(error, this.#view);
    const text = t(key, { place: placeOf(this.#server), minutes: String(this.#minutes) });
    this.#show(field ? this.#view : undefined);
    $("account-scope").hidden = $("account-no-account").hidden = true;
    if (calm) $("account-status").textContent = text;
    else this.#say(text);
    const button = $("account-again");
    if (field) {
      $(field).ariaInvalid = "true";
      $<HTMLInputElement>(field).select();
      $(field).focus();
    } else if (again) {
      button.textContent = t(again);
      button.hidden = false;
      button.focus();
    } else $("account-close").focus();
  }

  #say(problem: string) {
    $("account-problem").textContent = problem;
    $("account-problem").classList.toggle("problem", !!problem);
  }
}

function row(name: string, state: string, label: "account.signIn" | "account.signOut", run: () => void) {
  const item = element("li");
  const words = element("div");
  const title = element("strong", name);
  const button = element("button", t(label));
  title.id = `account-name-${name}`.replace(/\s/g, "-");
  button.id = `account-button-${name}`.replace(/\s/g, "-");
  // Otherwise all the buttons sound the same.
  button.setAttribute("aria-labelledby", `${button.id} ${title.id}`);
  if (label === "account.signIn") button.dataset.signIn = "";
  button.onclick = run;
  words.append(title, element("span", state));
  item.append(words, button);
  return item;
}
