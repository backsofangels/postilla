import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/stix-two-text/600.css";
import { EditorView } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Autosave } from "./autosave";
import { createState } from "./editor";
import { explain, type Key, language, t } from "./i18n";
import { Preview } from "./preview";
import { Versions } from "./versions";

interface Entry {
  name: string;
  path: string;
  folder: boolean;
}

const $ = (id: string) => document.getElementById(id)!;

const view = new EditorView({ parent: $("editor") });
const openFolders = new Set<string>();
const preview = new Preview((path, line) => openFile(path, line));
/** Long enough not to compile in the middle of a word. */
const COMPILE_DELAY = 1500;
let current: Autosave | undefined;
let compileTimer: ReturnType<typeof setTimeout> | undefined;
let changedSinceCompile = false;
let lastRequest = 0;

const readFile = (path: string) => invoke<string>("read_file", { path });
const writeFile = (path: string, text: string, expected: string) =>
  invoke<void>("save_file", { path, text, expected });

/** `unsaved` is for text that is not on disk: other messages never cover it. */
function showProblem(error: unknown, unsaved?: "first" | "copy-failed") {
  if (!unsaved && current && !current.clean) return;
  $("problem").hidden = false;
  $("problem-text").textContent = explain(error);
  $("save-copy").hidden = !unsaved;
  $("discard").hidden = unsaved !== "copy-failed";
}

function hideProblem() {
  $("problem").hidden = true;
}

/** Blocks typing and clicks while the text on screen is about to be replaced. */
async function blocking(work: () => Promise<void>) {
  document.body.inert = true;
  try {
    await work();
  } finally {
    document.body.inert = false;
  }
}

function showFile(path: string, text: string) {
  const file: Autosave = new Autosave(path, text, writeFile, (result) => {
    if (file !== current) return;
    if (typeof result === "object") {
      $("status").textContent = t("status.unsaved");
      showProblem(result.error, "first");
    } else {
      $("status").textContent = t(`status.${result}`);
      clearTimeout(compileTimer);
      if (result === "saving") changedSinceCompile = true;
      else {
        hideProblem();
        if (changedSinceCompile) compileTimer = setTimeout(compile, COMPILE_DELAY);
      }
    }
  });
  const cursor = path === current?.path ? view.state.selection.main.head : 0;
  current = file;
  view.setState(createState(path, text, (newText) => file.changed(newText)));
  view.dispatch({ selection: { anchor: Math.min(cursor, view.state.doc.length) }, scrollIntoView: true });
  $("editor").hidden = false;
  $("hint").hidden = true;
  $("status").textContent = "";
  hideProblem();
  markCurrent($("files"));
}

/** Compiles what is on disk, so it saves first. */
async function compile() {
  clearTimeout(compileTimer);
  const file = current;
  if (!file || !(await file.flush())) return;
  // The flush above asks for a compilation too: this is the one.
  clearTimeout(compileTimer);
  changedSinceCompile = false;
  await preview.compile(file.path);
}

function goToLine(number: number) {
  const { doc } = view.state;
  const line = doc.line(Math.max(1, Math.min(number, doc.lines)));
  view.dispatch({
    selection: { anchor: line.from, head: line.to },
    effects: EditorView.scrollIntoView(line.from, { y: "center" }),
  });
  view.focus();
}

function closeFile() {
  current = undefined;
  $("editor").hidden = true;
  $("hint").hidden = false;
  $("status").textContent = "";
  markCurrent($("files"));
}

async function openFile(path: string, line?: number) {
  const request = ++lastRequest;
  if (line && path === current?.path) return goToLine(line);
  try {
    const text = await readFile(path);
    if (current && !(await current.flush())) return;
    // A later click wins over a slow file.
    if (request !== lastRequest || path === current?.path) return;
    showFile(path, text);
    view.focus();
    if (line) goToLine(line);
    // Text saved a moment ago still waits for its compilation.
    if (changedSinceCompile) compile();
    else preview.follow(path);
  } catch (error) {
    if (request === lastRequest) showProblem(error);
  }
}

function markCurrent(list: HTMLElement) {
  for (const button of list.querySelectorAll<HTMLElement>("button[data-path]")) {
    if (button.dataset.path === current?.path) button.setAttribute("aria-current", "true");
    else button.removeAttribute("aria-current");
  }
}

async function fillList(list: HTMLElement, folder: string) {
  const entries = await invoke<Entry[]>("list_folder", { path: folder });
  const items = entries.map(async ({ name, path, folder: isFolder }) => {
    const item = document.createElement("li");
    if (!isFolder) {
      const button = document.createElement("button");
      button.textContent = name;
      button.dataset.path = path;
      button.onclick = () => openFile(path);
      item.append(button);
      return item;
    }
    const details = document.createElement("details");
    const summary = document.createElement("summary");
    const children = document.createElement("ul");
    summary.textContent = name;
    details.append(summary, children);
    if (openFolders.has(path)) {
      details.open = true;
      await fillList(children, path).catch(() => {});
    }
    details.ontoggle = () => {
      if (!details.open) openFolders.delete(path);
      else if (!openFolders.has(path)) {
        openFolders.add(path);
        fillList(children, path).catch(showProblem);
      }
    };
    item.append(details);
    return item;
  });
  list.replaceChildren(...(await Promise.all(items)));
  markCurrent(list);
}

async function refreshFiles() {
  const next = document.createElement("ul");
  next.id = "files";
  await fillList(next, "");
  // Replacing an identical list would drop the click or the focus in progress.
  if (next.outerHTML !== $("files").outerHTML) $("files").replaceWith(next);
}

/** Picks up what other programs did while the window was in the background. */
async function refresh() {
  // Closing the folder dialog also gives focus back, while the project is changing.
  if ($("project").hidden || document.body.inert) return;
  await refreshFiles().catch(showProblem);
  const file = current;
  if (!file?.clean) return;
  const saved = file.saved;
  const text = await readFile(file.path).catch(() => saved);
  if (file === current && file.clean && file.saved === saved && text !== saved) {
    showFile(file.path, text);
    compile();
  }
}

async function openFolder() {
  if (current && !(await current.flush())) return;
  await blocking(async () => {
    try {
      const name = await invoke<string | null>("open_folder");
      if (name === null) return;
      lastRequest++;
      openFolders.clear();
      clearTimeout(compileTimer);
      changedSinceCompile = false;
      preview.reset();
      closeFile();
      hideProblem();
      $("project-name").textContent = name;
      $("start").hidden = true;
      $("project").hidden = false;
      $("files").replaceChildren();
      await refreshFiles();
    } catch (error) {
      showProblem(error);
    }
  });
}

async function reloadOr(path: string, otherwise: () => Promise<void>) {
  try {
    showFile(path, await readFile(path));
  } catch {
    await otherwise();
  }
}

/** The way out when a save fails: the user's text goes to a new file, the original stays as it is. */
async function saveCopy() {
  const file = current;
  if (!file) return;
  await blocking(async () => {
    const text = file.text;
    try {
      const copy = await invoke<string>("save_copy", { path: file.path, text });
      if (file.text !== text) return;
      file.discard();
      await reloadOr(file.path, async () => showFile(copy, text));
      await refreshFiles();
      $("status").textContent = t("status.copySaved", { file: copy });
      if (current) preview.compile(current.path);
    } catch (error) {
      showProblem(error, file.clean ? undefined : "copy-failed");
    }
  });
}

async function discard() {
  const file = current;
  if (!file) return;
  await blocking(async () => {
    const sure = await invoke<boolean>("confirm", {
      question: t("discard.question", { file: file.path }),
      yes: t("problem.discard"),
      no: t("discard.keep"),
    });
    if (!sure) return;
    file.discard();
    hideProblem();
    await reloadOr(file.path, async () => closeFile());
  });
}

/** Shows what is on disk after an attempt to go back to another version. */
async function replaced() {
  const file = current;
  preview.resume();
  await refreshFiles().catch(showProblem);
  if (!file) return;
  const text = await readFile(file.path).catch(() => undefined);
  if (text === undefined) closeFile();
  else if (text !== file.saved) showFile(file.path, text);
  if (current) compile();
}

new Versions({
  name: () => $("project-name").textContent!,
  flush: async () => !current || current.flush(),
  blocking,
  pause: () => {
    clearTimeout(compileTimer);
    return preview.pause();
  },
  replaced,
  say: (text) => ($("status").textContent = text),
});

document.documentElement.lang = language;
for (const element of document.querySelectorAll<HTMLElement>("[data-t]")) {
  element.textContent = t(element.dataset.t as Key);
}
for (const element of document.querySelectorAll<HTMLElement>("[data-t-label]")) {
  element.ariaLabel = t(element.dataset.tLabel as Key);
}
for (const element of document.querySelectorAll<HTMLInputElement>("[data-t-placeholder]")) {
  element.placeholder = t(element.dataset.tPlaceholder as Key);
}
for (const button of document.querySelectorAll<HTMLElement>("[data-open-folder]")) {
  button.onclick = openFolder;
}
$("save-copy").onclick = saveCopy;
$("discard").onclick = discard;
$("pdf-compile").onclick = compile;

window.addEventListener("focus", refresh);
window.addEventListener("keydown", (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
  if (event.key.toLowerCase() === "s") {
    event.preventDefault();
    current?.flush();
  } else if (event.key === "Enter") {
    event.preventDefault();
    event.stopPropagation();
    compile();
  }
}, true); // Before the editor, where Ctrl+Enter adds a line.
// Reloading the page (F5) would drop the text typed in the last second.
window.addEventListener("beforeunload", (event) => {
  if (!current || current.clean) return;
  current.flush();
  event.preventDefault();
});
getCurrentWindow().onCloseRequested(async (event) => {
  if (current && !(await current.flush())) event.preventDefault();
});
