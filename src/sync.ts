import { invoke } from "@tauri-apps/api/core";
import { withAuthor } from "./author";
import { chooseTexts, type Conflict, type Picks } from "./conflicts";
import { explain, t } from "./i18n";
import { $, busy } from "./window";
import { fileList, type Status } from "./versions";

interface Synced {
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
}

const LISTED = 8;

/** The panel that exchanges versions with the collaborators. */
export class Sync {
  #dialog = $<HTMLDialogElement>("sync");
  #message = $<HTMLInputElement>("sync-message");

  constructor(private project: Project) {
    $("open-sync").onclick = () => this.#open();
    $("sync-form").onsubmit = (event) => {
      event.preventDefault();
      this.#run();
    };
    $("sync-stop").onclick = () => invoke("stop_sync");
  }

  async #open() {
    if (!(await this.project.flush())) return;
    $("sync-fields").hidden = true;
    $("sync-place").textContent = "";
    this.#say("");
    try {
      const place = await invoke<string>("sync_place");
      const { changes, separate } = await invoke<Status>("versions_status");
      $("sync-place").textContent = t("sync.with", { place });
      $("sync-files").replaceChildren(...fileList(changes));
      $("sync-note").textContent = separate.length ? t("save.separate", { files: separate.join(", ") }) : "";
      $("sync-fields").hidden = !changes.length;
      this.#message.value = "";
      this.#dialog.showModal();
      // Without new text there is nothing to ask.
      if (changes.length) this.#message.focus();
      else await this.#run();
    } catch (error) {
      this.#say(explain(error), true);
      this.#dialog.showModal();
    }
  }

  /** With the texts chosen by the user, when there are any. */
  async #run(resolution?: { mine: string; theirs: string; picks: Picks[] }): Promise<void> {
    let result: Synced | undefined;
    let failure = "";
    const values = { message: this.#message.value.trim(), joined: t("sync.joinedMessage"), resolution };
    const work = async () => {
      const stop = $("sync-stop");
      this.#say(t("sync.running"));
      stop.hidden = false;
      stop.focus();
      try {
        const done = await this.project.changing(async () => {
          await withAuthor(async (author) => {
            result = await invoke<Synced>("sync", { ...values, author });
          });
        });
        // The reason is in the window behind.
        if (!done) this.#dialog.close();
      } catch (error) {
        failure = explain(error);
      } finally {
        stop.hidden = true;
      }
    };
    await busy(this.#dialog, work, $("sync-content"));
    if (result?.saved) $("sync-fields").hidden = true;
    this.#say(failure || (result ? report(result, !!resolution) : ""), !!failure || (!!result && !finished(result)));
    $("sync-close").focus();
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

const finished = ({ conflicts, inTheWay, problem }: Synced) => !conflicts.length && !inTheWay.length && !problem;

const names = (all: string[]) => {
  const files = all.filter((path) => !/^postille\/[^/]+\.json$/.test(path));
  const comments = all.length - files.length;
  return [listed(files), comments ? t("save.comments", { n: String(comments) }) : ""].filter(Boolean).join(", ");
};

export const listed = (files: string[]) =>
  files.slice(0, LISTED).join(", ") + (files.length > LISTED ? ` ${t("save.others", { n: String(files.length - LISTED) })}` : "");

/** `chosen`: the user has just decided about the texts, so those choices are in a version too. */
function report(result: Synced, chosen: boolean) {
  const { saved, received, sent, conflicts, inTheWay, problem } = result;
  const parts: string[] = [];
  if (received.length) parts.push(t("sync.received", { files: names(received) }));
  if (sent) parts.push(t("sync.sent"));
  if (conflicts.length) parts.push(t("sync.conflict", { files: names(conflicts.map(({ path }) => path)) }));
  if (inTheWay.length) parts.push(t("sync.inTheWay", { files: names(inTheWay) }));
  if (problem) parts.push(explain(problem));
  if (finished(result)) return parts.join(" ") || t("sync.same");
  if (saved || chosen) parts.push(t("sync.savedHere"));
  return parts.join(" ");
}
