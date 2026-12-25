import { invoke } from "@tauri-apps/api/core";
import { type Key, language, t } from "./i18n";
import { $ } from "./window";

export interface Programs {
  git: { state: "ready" | "missing" | "old" | "broken"; version: string | null };
  miktex: { state: "ready" | "missing" | "other" };
}

/** The same page that `open_setup_guide` opens: shown when the browser does not. */
export const GUIDE = `https://backsofangels.github.io/postilla/installa/${language === "it" ? "" : "en/"}`;

/** Set once the panel has opened by itself. */
const SEEN = "postilla.programsShown";

let last: Programs | undefined;
let checking = false;
let checked = () => {};

export const needsPrograms = (error: unknown) => error === "no_git" || error === "old_git" || error === "no_engine";

/** True until a check says otherwise. */
export const gitReady = () => !last || last.git.state === "ready";

const allReady = ({ git, miktex }: Programs) => git.state === "ready" && miktex.state === "ready";

export function gitStatus({ state, version }: Programs["git"]) {
  if (state === "ready") return t("programs.ready");
  if (state === "missing") return t("programs.missing");
  if (state === "broken") return t("programs.gitBroken");
  return version ? t("programs.old", { version }) : t("programs.oldUnknown");
}

export const miktexStatus = ({ state }: Programs["miktex"]) =>
  t(state === "ready" ? "programs.ready" : state === "missing" ? "programs.missing" : "programs.otherLatex");

/** What to say after a check. `before`: what the check the user asked to repeat had found. */
export function summary(now: Programs, before?: Programs): Key | undefined {
  if (allReady(now)) return "programs.allReady";
  if (!before) return;
  const same = before.git.state === now.git.state && before.miktex.state === now.miktex.state;
  return same ? "programs.unchanged" : "programs.partly";
}

/** The line of the start screen, or nothing. */
export function missingLine({ git, miktex }: Programs) {
  const names = [git.state === "ready" ? "" : "Git", miktex.state === "ready" ? "" : "MiKTeX"].filter(Boolean);
  if (!names.length) return "";
  if (names.length === 2) return t("programs.startBoth");
  const absent = (names[0] === "Git" ? git : miktex).state === "missing";
  return t(absent ? "programs.startMissing" : "programs.startNotReady", { name: names[0] });
}

function show() {
  if (!last) return;
  const { git, miktex } = last;
  for (const [id, state, text] of [
    ["programs-git", git.state, gitStatus(git)],
    ["programs-miktex", miktex.state, miktexStatus(miktex)],
  ]) {
    $(id).textContent = text;
    $(id).classList.toggle("ready", state === "ready");
    $(`${id}-without`).hidden = state === "ready";
  }
  $("programs-title").textContent = t(allReady(last) ? "programs.title" : "programs.titleMissing");
  const line = missingLine(last);
  $("settings-programs").textContent = line || t("programs.ready");
  $("start-missing").hidden = !line;
  $("start-missing-text").textContent = line;
  $("start-missing-how").textContent = t(git.state !== "ready" && miktex.state !== "ready" ? "programs.howBoth" : "programs.how");
}

/** `again`: the user asked, so the answer says whether anything changed. */
export async function checkPrograms(again = false) {
  if (checking) return;
  checking = true;
  $("programs-check").ariaDisabled = "true";
  // Emptied first, so that the same answer is announced again.
  $("programs-status").textContent = "";
  const before = again ? last : undefined;
  try {
    last = await invoke<Programs>("check_programs");
    show();
    const key = summary(last, before);
    $("programs-status").textContent = key ? t(key) : "";
    checked();
  } catch {
    // Silent unless the user is looking: nothing else depends on this check.
    if ($<HTMLDialogElement>("programs").open) $("programs-status").textContent = t("programs.checkFailed");
    if (!last) $("settings-programs").textContent = t("programs.checkFailed");
  } finally {
    checking = false;
    $("programs-check").ariaDisabled = "false";
  }
}

function open() {
  const dialog = $<HTMLDialogElement>("programs");
  if (dialog.open) return;
  $("programs-address").hidden = true;
  const behind = document.querySelectorAll<HTMLElement>("dialog:modal");
  // Otherwise one Esc can close both panels.
  for (const other of behind) other.setAttribute("closedby", "none");
  dialog.addEventListener("close", () => behind.forEach((other) => other.removeAttribute("closedby")), { once: true });
  dialog.showModal();
  checkPrograms();
}

/** For an action the user asked for, never for what runs by itself. True if `error` is about a program. */
export function offerPrograms(error: unknown) {
  if (!needsPrograms(error)) return false;
  open();
  return true;
}

/** Call once. `onChecked` runs after every check that answers. */
export async function startPrograms(onChecked: () => void) {
  checked = onChecked;
  for (const button of document.querySelectorAll<HTMLElement>("[data-open-programs]")) button.onclick = open;
  $("programs-check").onclick = () => checkPrograms(true);
  $("programs-guide").onclick = async () => {
    $("programs-address").hidden = true;
    try {
      await invoke("open_setup_guide", { language });
    } catch {
      $("programs-url").textContent = GUIDE;
      $("programs-address").hidden = false;
    }
  };
  await checkPrograms();
  // Not over a project or another question the user has got to in the meantime.
  if (!last || allReady(last) || localStorage.getItem(SEEN)) return;
  if ($("start").hidden || document.querySelector("dialog:modal")) return;
  localStorage.setItem(SEEN, "1");
  open();
}
