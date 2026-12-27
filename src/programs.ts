import { invoke } from "@tauri-apps/api/core";
import { type Key, language, t } from "./i18n";
import { $ } from "./window";

export interface Programs {
  git: { state: "ready" | "missing" | "old" | "broken"; version: string | null; installable: boolean };
  miktex: { state: "ready" | "missing" | "other"; latex: "miktex" | "mactex" | "either"; installable: boolean };
}

type Program = keyof Programs;
const PROGRAMS: Program[] = ["git", "miktex"];

/** The same page that `open_setup_guide` opens: shown when the browser does not. */
export const GUIDE = `https://backsofangels.github.io/postilla/installa/${language === "it" ? "" : "en/"}`;

/** Set once the panel has opened by itself. */
const SEEN = "postilla.programsShown";

let last: Programs | undefined;
/** A check or the start of an installation: one at a time, as both write the status. */
let busy = false;
let checked = () => {};

export const needsPrograms = (error: unknown) => error === "no_git" || error === "old_git" || error === "broken_git" || error === "no_engine";

const allReady = ({ git, miktex }: Programs) => git.state === "ready" && miktex.state === "ready";

export function gitStatus({ state, version }: Programs["git"]) {
  if (state === "ready") return t("programs.ready");
  if (state === "missing") return t("programs.missing");
  if (state === "broken") return t("programs.gitBroken");
  return version ? t("programs.old", { version }) : t("programs.oldUnknown");
}

export function miktexStatus({ state, latex }: Programs["miktex"]) {
  if (state === "ready") return t("programs.ready");
  if (state === "missing") return t("programs.missing");
  return t(latex === "either" ? "programs.otherLatexMac" : "programs.otherLatex");
}

export function latexName({ latex }: Programs["miktex"]) {
  if (latex === "either") return t("programs.latexEither");
  return latex === "mactex" ? "MacTeX" : "MiKTeX";
}

/** The label of the install button, or no button. */
export function installLabel({ state, installable }: Programs[Program]): Key | undefined {
  if (state === "ready" || !installable) return;
  return state === "old" ? "programs.update" : "programs.install";
}

/** What to say after a check. `before`: what the check the user asked to repeat had found. */
export function summary(now: Programs, before?: Programs): Key | undefined {
  if (allReady(now)) return "programs.allReady";
  if (!before) return;
  const same = before.git.state === now.git.state && before.miktex.state === now.miktex.state;
  return same ? "programs.unchanged" : "programs.partly";
}

/** The line of the start screen, or nothing. */
export function missingLine({ git, miktex }: Programs) {
  const names = [git.state === "ready" ? "" : "Git", miktex.state === "ready" ? "" : latexName(miktex)].filter(Boolean);
  if (!names.length) return "";
  if (names.length === 2) return t(miktex.latex === "either" ? "programs.startBothMac" : "programs.startBoth");
  const absent = (names[0] === "Git" ? git : miktex).state === "missing";
  return t(absent ? "programs.startMissing" : "programs.startNotReady", { name: names[0] });
}

function show() {
  if (!last) return;
  const { git, miktex } = last;
  $("programs-miktex-title").textContent = latexName(miktex);
  for (const [id, state, text] of [
    ["programs-git", git.state, gitStatus(git)],
    ["programs-miktex", miktex.state, miktexStatus(miktex)],
  ]) {
    $(id).textContent = text;
    $(id).classList.toggle("ready", state === "ready");
    $(`${id}-without`).hidden = state === "ready";
  }
  for (const program of PROGRAMS) {
    const button = $(`programs-${program}-install`);
    const key = installLabel(last[program]);
    const focused = document.activeElement === button;
    if (key) button.textContent = t(key);
    button.hidden = !key;
    if (!key && focused) $("programs-check").focus();
  }
  $("programs-title").textContent = t(allReady(last) ? "programs.title" : "programs.titleMissing");
  const line = missingLine(last);
  $("settings-programs").textContent = line || t("programs.ready");
  $("start-missing").hidden = !line;
  $("start-missing-text").textContent = line;
  $("start-missing-how").textContent = t(git.state !== "ready" && miktex.state !== "ready" ? "programs.howBoth" : "programs.how");
}

function setBusy(value: boolean) {
  busy = value;
  for (const id of ["programs-check", "programs-git-install", "programs-miktex-install"]) $(id).ariaDisabled = String(value);
}

async function install(program: Program) {
  if (busy) return;
  setBusy(true);
  $("programs-status").textContent = "";
  try {
    // False: the user said no to the system's question, and there is nothing to add.
    if (await invoke<boolean>("install_program", { program, language })) $("programs-status").textContent = t("programs.follow");
  } catch {
    $("programs-status").textContent = t("programs.installFailed");
  } finally {
    setBusy(false);
  }
}

/** `again`: the user asked, so the answer says whether anything changed. */
export async function checkPrograms(again = false) {
  if (busy) return;
  setBusy(true);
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
    setBusy(false);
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
  for (const program of PROGRAMS) $(`programs-${program}-install`).onclick = () => install(program);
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
