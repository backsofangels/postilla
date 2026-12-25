import { invoke } from "@tauri-apps/api/core";
import { type Access, accessFor, askAccount, offerAccess } from "./account";
import { placeOf, serverOf } from "./address";
import { withAuthor } from "./author";
import { chooseTexts, type Conflict, type Picks } from "./conflicts";
import { explain, language, t } from "./i18n";
import { offerPrograms } from "./programs";
import type { Sharing } from "./invite";
import { $, busy, visible } from "./window";
import { fileList, type Status } from "./versions";

export interface Synced {
  saved: boolean;
  received: string[];
  sent: boolean;
  conflicts: Conflict[];
  /** The two versions the conflicts come from. */
  between: [string, string] | null;
  inTheWay: string[];
  problem: string | null;
}

interface Project {
  flush: () => Promise<boolean>;
  changing: (work: () => Promise<void>) => Promise<boolean>;
  say: (text: string) => void;
  /** The project is only on this computer. */
  share: () => void;
  invite: () => void;
}

const LISTED = 8;

/** The panel that exchanges versions with the collaborators. */
export class Sync {
  #dialog = $<HTMLDialogElement>("sync");
  #message = $<HTMLInputElement>("sync-message");
  #sharing: Sharing | undefined;

  constructor(private project: Project) {
    $("open-sync").onclick = () => this.open();
    $("open-invite").onclick = () => {
      this.#dialog.close();
      this.project.invite();
    };
    $("sync-form").onsubmit = (event) => {
      event.preventDefault();
      this.#run();
    };
    $("sync-stop").onclick = () => invoke("stop_sync");
  }

  async open() {
    if (!(await this.project.flush())) return;
    $("sync-fields").hidden = $("open-invite").hidden = $("sync-access").hidden = true;
    this.#sharing = undefined;
    $("sync-place").textContent = "";
    this.#say("");
    try {
      this.#sharing = await invoke<Sharing>("sharing");
      const { changes, separate } = await invoke<Status>("versions_status");
      $("sync-place").textContent = t("sync.with", { place: visible(this.#sharing.place) });
      $("open-invite").hidden = false;
      $("sync-files").replaceChildren(...fileList(changes));
      $("sync-note").textContent = separate.length ? t("save.separate", { files: separate.join(", ") }) : "";
      $("sync-fields").hidden = !changes.length;
      this.#message.value = "";
      this.#dialog.showModal();
      // Without new text there is nothing to ask.
      if (changes.length) this.#message.focus();
      else await this.#run();
    } catch (error) {
      if (error === "no_shared") return this.project.share();
      if (offerPrograms(error)) return;
      this.#say(reason(error, this.#place), true);
      this.#dialog.showModal();
    }
  }

  get #place() {
    return this.#sharing ? placeOf(this.#sharing.server ?? serverOf(this.#sharing.address)) : "";
  }

  /** With the texts chosen by the user, when there are any. */
  async #run(resolution?: { mine: string; theirs: string; picks: Picks[] }): Promise<void> {
    let result: Synced | undefined;
    let failure: unknown;
    let access: Access | undefined;
    $("sync-access").hidden = true;
    const values = { message: this.#message.value.trim(), joined: t("sync.joinedMessage"), resolution };
    const work = async () => {
      const stop = $("sync-stop");
      // Where Postilla has the account, no other window appears.
      this.#say(this.#sharing?.server ? t("sync.running") : `${t("sync.running")} ${t("sync.signIn")}`);
      stop.hidden = false;
      stop.focus();
      try {
        const done = await this.project.changing(async () => {
          await withAuthor(async (author) => {
            result = await invoke<Synced>("sync", { ...values, author, interface: language });
          });
        });
        // The reason is in the window behind.
        if (!done) this.#dialog.close();
      } catch (error) {
        failure = error;
      }
      if (this.#sharing) access = await accessFor(failure ?? result?.problem, this.#sharing.address);
      stop.hidden = true;
    };
    await busy(this.#dialog, work, $("sync-content"));
    // The user said no to contacting the server: nothing went wrong.
    if (failure === "stopped") return this.#dialog.close();
    if (result?.saved) $("sync-fields").hidden = true;
    const place = this.#place;
    const text = failure ? reason(failure, place) : result ? report(result, !!resolution, place) : "";
    this.#say(text, !!failure || (!!result && !finished(result)));
    offerAccess($("sync-access"), access);
    (access ? $("sync-access") : $("sync-close")).focus();
    offerPrograms(failure);
    $("sync-access").onclick = async () => {
      // Then it goes on by itself, with the same words and the same choices.
      if (access && (await askAccount(access.server, !!access.user))) await this.#run(resolution);
    };
    if (result?.between && !failure) {
      const [mine, theirs] = result.between;
      const picks = await chooseTexts(result.conflicts);
      if (picks) return this.#run({ mine, theirs, picks });
    }
    if (result && finished(result)) this.project.say(t("status.synced"));
  }

  #say(text: string, problem = false) {
    $("sync-status").textContent = text;
    $("sync-status").classList.toggle("problem", problem);
  }
}

/** Some sentences belong to other panels, and need the name of the server. */
export function reason(error: unknown, place: string) {
  if (error === "unclear") return t("share.unclear");
  if (error === "too_many") return t("account.tooMany", { place });
  if (error === "service") return t("account.failed", { place });
  return explain(error);
}

const finished = ({ conflicts, inTheWay, problem }: Synced) => !conflicts.length && !inTheWay.length && !problem;

const names = (all: string[]) => {
  const files = all.filter((path) => !/^postille\/[^/]+\.json$/.test(path));
  const comments = all.length - files.length;
  return [listed(files), comments ? t("save.comments", { n: String(comments) }) : ""].filter(Boolean).join(", ");
};

export const listed = (files: string[]) =>
  files.slice(0, LISTED).join(", ") + (files.length > LISTED ? ` ${t("save.others", { n: String(files.length - LISTED) })}` : "");

/** `chosen`: the user has just decided about the texts, so those choices are in a version too. */
function report(result: Synced, chosen: boolean, place: string) {
  const { saved, received, sent, conflicts, inTheWay, problem } = result;
  const parts: string[] = [];
  if (received.length) parts.push(t("sync.received", { files: names(received) }));
  if (sent) parts.push(t("sync.sent"));
  if (conflicts.length) parts.push(t("sync.conflict", { files: names(conflicts.map(({ path }) => path)) }));
  if (inTheWay.length) parts.push(t("sync.inTheWay", { files: names(inTheWay) }));
  if (problem) parts.push(reason(problem, place));
  if (finished(result)) return parts.join(" ") || t("sync.same");
  if (saved || chosen) parts.push(t("sync.savedHere"));
  return parts.join(" ");
}
