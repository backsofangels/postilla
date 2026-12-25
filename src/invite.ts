import { invoke } from "@tauri-apps/api/core";
import { type Account, askAccount, hasAccounts } from "./account";
import { GITHUB, invitationPage, placeOf, serverOf, webAddress } from "./address";
import { type Key, language, t } from "./i18n";
import { reason } from "./sync";
import { $, busy, copy, visible } from "./window";

/** Where the open project is shared. */
export interface Sharing {
  address: string;
  place: string;
  server: string | null;
  kind: Account["kind"] | null;
  user: string | null;
}

interface Person {
  user: string | null;
  name: string | null;
  email: string | null;
}

type Invited = "invited" | "added" | "already";

const DOWNLOAD = "https://github.com/backsofangels/postilla/releases";

/** The panel that gives a colleague access to the project, and the words to send them. */
export class Invite {
  #dialog = $<HTMLDialogElement>("invite");
  #who = $<HTMLInputElement>("invite-who");
  #message = $<HTMLTextAreaElement>("invite-message");
  #sharing!: Sharing;
  /** The one to confirm. */
  #person: Person | undefined;
  /** The message as Postilla wrote it, and what the user made of each one: it comes back with it. */
  #original = "";
  #edited = new Map<string, string>();
  /** Grows with each opening. */
  #request = 0;

  constructor(private project: { name: () => string }) {
    $("invite-form").onsubmit = (event) => {
      event.preventDefault();
      this.#run();
    };
    this.#who.oninput = () => this.#ask();
    this.#message.oninput = () => {
      this.#edited.set(this.#original, this.#message.value);
      $("invite-copied").textContent = "";
    };
    $("invite-copy").onclick = () => this.#copy();
    $("invite-another").onclick = () => {
      $("invite-status").textContent = "";
      this.#showForm();
    };
  }

  /** `shared`: the place where the project has just gone. */
  async open(shared?: string) {
    const request = ++this.#request;
    for (const id of ["invite-form", "invite-server", "invite-letter", "invite-another"]) $(id).hidden = true;
    $("invite-status").textContent = shared ? t("invite.shared", { place: visible(shared) }) : "";
    this.#check(t("invite.checking"));
    if (!this.#dialog.open) this.#dialog.showModal();
    try {
      const sharing = await invoke<Sharing>("sharing");
      const accounts = !!sharing.server || (await hasAccounts(serverOf(sharing.address)));
      if (request !== this.#request) return;
      this.#sharing = sharing;
      this.#check("");
      if (accounts) return this.#showForm();
      $("invite-server").hidden = false;
      this.#write("invite.messageServer", t("invite.letter"), true);
      $("invite-copy").classList.add("primary");
      $("invite-copy").focus();
    } catch (error) {
      if (request === this.#request) this.#check(reason(error, ""), true);
    }
  }

  #check(text: string, problem = false) {
    $("invite-check").textContent = text;
    $("invite-check").classList.toggle("problem", problem);
  }

  get #server() {
    return this.#sharing.server ?? serverOf(this.#sharing.address);
  }

  get #place() {
    return placeOf(this.#server);
  }

  get #github() {
    return this.#sharing.kind ? this.#sharing.kind === "github" : this.#server === GITHUB;
  }

  #showForm() {
    $("invite-form").hidden = false;
    $("invite-another").hidden = true;
    $("invite-copy").classList.remove("primary");
    $("invite-label").textContent = this.#github ? t("invite.user", { place: this.#place }) : t("invite.userOrEmail");
    $("invite-hint").textContent = t(this.#github ? "invite.hintUser" : "invite.hintEmail");
    this.#ask();
    this.#who.focus();
  }

  /** The first step: nobody has been found yet. */
  #ask() {
    this.#person = undefined;
    $("invite-person").hidden = true;
    $("invite-hint").hidden = false;
    $("invite-confirm").textContent = t("invite.find");
    $("invite-problem").textContent = "";
    this.#who.ariaInvalid = null;
    // On GitLab an email is enough.
    if (this.#github) this.#write("invite.messageAsk", t("invite.ask"), false);
    else $("invite-letter").hidden = true;
  }

  #write(key: Key, title: string, open: boolean, who = "") {
    const { address } = this.#sharing;
    this.#original = t(key, {
      project: this.project.name(),
      // On these servers the colleague goes in with an account, not with a key.
      address: key === "invite.messageServer" ? address : webAddress(address),
      accept: invitationPage(address),
      download: DOWNLOAD,
      place: this.#place,
      who,
    });
    this.#message.value = this.#edited.get(this.#original) ?? this.#original;
    $("invite-letter-title").textContent = title;
    $("invite-copied").textContent = "";
    $("invite-letter").hidden = false;
    $<HTMLDetailsElement>("invite-letter").open = open;
  }

  /** Finds the person, then invites them: a wrong name would give the whole project to a stranger. */
  async #run(): Promise<void> {
    $("invite-problem").textContent = "";
    if (!this.#sharing.user && !(await this.#signIn())) return;
    const person = this.#person;
    const who = person ? nameOf(person) : this.#who.value.trim();
    let found: Person | undefined;
    let invited: Invited | undefined;
    let problem: unknown;
    await busy(this.#dialog, async () => {
      try {
        if (person) invited = await invoke<Invited>("invite", { who, interface: language });
        else found = await invoke<Person>("find_person", { who });
      } catch (error) {
        problem = error;
      }
    });
    if (problem === "sign_in_again") {
      if (await this.#signIn()) return this.#run();
      return;
    }
    // The user said no in the question.
    if (problem === "stopped") return;
    if (problem) return this.#explain(problem, who);
    if (found) this.#confirm(found);
    if (invited && person) this.#finish(invited, person);
  }

  async #signIn() {
    const account = await askAccount(this.#server);
    if (account) this.#sharing = { ...this.#sharing, server: account.server, kind: account.kind, user: account.user };
    else $("invite-confirm").focus();
    return !!account;
  }

  #confirm(person: Person) {
    this.#person = person;
    const { user, name, email } = person;
    $("invite-found").textContent = user
      ? t(name ? "invite.person" : "invite.personOnly", { name: visible(name ?? ""), user: visible(user) })
      : t("invite.byEmail", { email: visible(email ?? "") });
    $("invite-power").textContent = t(this.#github ? "invite.power" : "invite.powerMore");
    $("invite-person").hidden = false;
    $("invite-hint").hidden = $("invite-letter").hidden = true;
    $("invite-confirm").textContent = t("invite.confirm", { who: nameOf(person) });
    $("invite-confirm").focus();
  }

  #finish(invited: Invited, person: Person) {
    const who = nameOf(person);
    const { status, letter } = outcome(invited, this.#github, !person.user);
    $("invite-status").textContent = status.map((key) => t(key, { who })).join(" ");
    $("invite-form").hidden = true;
    $("invite-another").hidden = false;
    this.#who.value = "";
    this.#write(letter, t("invite.letterFor", { who }), true, who);
    $("invite-copy").classList.add("primary");
    $("invite-copy").focus();
  }

  #explain(error: unknown, who: string) {
    const key = inviteProblem(error);
    $("invite-problem").textContent = t(key, { place: this.#place, who, user: visible(this.#sharing.user ?? "") });
    if (error === "need_username") $<HTMLDetailsElement>("invite-letter").open = true;
    if (error !== "need_username" && error !== "no_person") return $("invite-confirm").focus();
    this.#who.ariaInvalid = "true";
    this.#who.select();
    this.#who.focus();
  }

  async #copy() {
    const copied = await copy(this.#message.value);
    $("invite-copied").textContent = t(copied ? "invite.copied" : "invite.notCopied");
    if (copied) return;
    this.#message.focus();
    this.#message.select();
  }
}

const nameOf = ({ user, email }: Person) => visible(user ?? email ?? "");

export function inviteProblem(error: unknown): Key {
  switch (error) {
    case "no_person":
      return "invite.unknown";
    case "need_username":
      return "invite.notEmail";
    case "not_owner":
      return "invite.notOwner";
    case "offline":
      return "account.offline";
    case "too_many":
      return "account.tooMany";
    default:
      return "invite.failed";
  }
}

/** What happened, and the message for the colleague. Who is known only by email may have no account yet. */
export function outcome(invited: Invited, github: boolean, byEmail: boolean): { status: Key[]; letter: Key } {
  if (invited === "added") return { status: ["invite.added"], letter: "invite.messageAdded" };
  if (invited === "already") {
    return { status: ["invite.already"], letter: byEmail ? "invite.messageEmail" : "invite.messageAdded" };
  }
  return github
    ? { status: ["invite.invited", "invite.expires"], letter: "invite.messageUser" }
    : { status: ["invite.invited"], letter: "invite.messageEmail" };
}
