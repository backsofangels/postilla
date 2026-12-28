import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/stix-two-text/600.css";
import { EditorView } from "@codemirror/view";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Autosave } from "./autosave";
import { fromFolder, NO_SYMBOLS, suggestions, type Symbols } from "./complete";
import { Comments } from "./comments";
import { createState } from "./editor";
import { Files, nameOf, up } from "./files";
import { openSearchPanel } from "./find";
import { explain, type Key, language, t } from "./i18n";
import { Invite } from "./invite";
import { NewProject } from "./new-project";
import { Others } from "./others";
import { type Heading, type Outline, outline } from "./outline";
import { Palette } from "./palette";
import { Preview } from "./preview";
import { needsPrograms, startPrograms } from "./programs";
import { ProjectSearch } from "./search";
import { Settings } from "./settings";
import { Setup } from "./setup";
import { Share } from "./share";
import { Shared } from "./shared";
import { spelling, spellingOn, toggleSpelling } from "./spelling";
import { listed as shortList, Sync } from "./sync";
import { startTheme, themed } from "./theme";
import { startUpdates } from "./update";
import { Versions } from "./versions";
import { $, blocking, element } from "./window";

interface Entry {
  name: string;
  path: string;
  folder: boolean;
}

const view = new EditorView({ parent: $("editor") });
const openFolders = new Set<string>();
const preview: Preview = new Preview(
  (path, line) => openFile(path, line),
  () => updateShowInPdf(),
  (main): Promise<string | undefined> => setup.useXelatex(main),
);
/** Long enough not to compile in the middle of a word. */
const COMPILE_DELAY = 1500;
let current: Autosave | undefined;
let compileTimer: ReturnType<typeof setTimeout> | undefined;
let changedSinceCompile = false;
let lastRequest = 0;
let sharingRequest = 0;
let symbols: Symbols = NO_SYMBOLS;
let symbolsRequest = 0;
let commentCounts = new Map<string, number>();
let outlineTimer: ReturnType<typeof setTimeout> | undefined;
let outlineRequest = 0;
let headings: Heading[] = [];

const readFile = (path: string) => invoke<string>("read_file", { path });
const writeFile = (path: string, text: string, expected: string) =>
  invoke<void>("save_file", { path, text, expected });

/** The bar can cut a long text: the whole one is in its title. */
function say(text: string) {
  $("status").textContent = $("status").title = text;
}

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
  $("discard").hidden = true;
}

function showFile(path: string, text: string, cursor = path === current?.path ? view.state.selection.main.head : 0) {
  const file: Autosave = new Autosave(path, text, writeFile, (result) => {
    if (file !== current) return;
    if (typeof result === "object") {
      const inUse = result.error === "in_use";
      // The compilation holds the file: not a problem to solve, the save is only late.
      if (inUse && preview.running) {
        say(t("status.waiting"));
        if ($("discard").hidden) hideProblem();
      } else {
        say(t("status.unsaved"));
        // A retry must not take away the choice offered after a failed copy.
        if (!inUse || $("discard").hidden) showProblem(result.error, "first");
      }
    } else {
      say(t(`status.${result}`));
      clearTimeout(compileTimer);
      if (result === "saving") changedSinceCompile = true;
      else {
        hideProblem();
        if (changedSinceCompile) compileTimer = setTimeout(compile, COMPILE_DELAY);
      }
    }
  });
  if (path !== current?.path) palette.close();
  current = file;
  const mainFolder = () => up(preview.main || path);
  const latexOnly = suggestions(() => symbols, mainFolder);
  const changed = (newText: () => string) => {
    file.changed(newText);
    scheduleOutline();
  };
  const extra = [
    comments.extension(path),
    others.extension(),
    themed(),
    spellable(path) ? spelling() : [],
    EditorView.updateListener.of(({ selectionSet }) => selectionSet && markSection()),
  ];
  view.setState(createState(path, text, changed, extra, latexOnly));
  view.dispatch({ selection: { anchor: Math.min(cursor, view.state.doc.length) }, scrollIntoView: true });
  $("editor").hidden = false;
  $("hint").hidden = true;
  say("");
  hideProblem();
  markCurrent($("files"));
  updateShowInPdf();
  updateOptions();
  scheduleOutline();
  preview.forget();
  others.refresh();
}

const spellable = (path: string) => /\.(tex|ltx)$/i.test(path);

function updateOptions() {
  $("pdf-options").hidden = !current || !symbols.documents.length;
  $("spelling").hidden = !current || !spellable(current.path);
  $("spelling").ariaPressed = String(spellingOn());
  $("open-palette").hidden = !current || !spellable(current.path);
}

/** After the typing or the operation in progress. */
function scheduleOutline() {
  clearTimeout(outlineTimer);
  // A reading already on its way is of the text before.
  outlineRequest++;
  outlineTimer = setTimeout(updateOutline, 300);
}

async function updateOutline() {
  // Nothing may read the files while they are being replaced.
  if (document.body.inert) return scheduleOutline();
  const request = ++outlineRequest;
  const path = current?.path ?? (preview.main || symbols.documents[0]);
  if ($("project").hidden || !path || !symbols.documents.length) return hideOutline();
  const main = await invoke<string>("main_file", { path, shown: preview.main }).catch(
    // A file with no document of its own, such as a note.
    () => preview.main || symbols.documents[0],
  );
  const result = await outline(
    main,
    symbols.files,
    async (file) => (file === current?.path ? current.text : readFile(file)),
    () => request !== outlineRequest || document.body.inert,
  );
  if (request !== outlineRequest) return;
  if (result) showOutline(result);
  else scheduleOutline();
}

function hideOutline() {
  $("outline").hidden = true;
  $("outline-list").replaceChildren();
  headings = [];
}

function showOutline({ headings: next, words, unread }: Outline) {
  $("outline").hidden = false;
  $("words").textContent = t("outline.words", { n: words.toLocaleString(language) });
  $("outline-note").textContent = unread.length
    ? t("outline.unread", { files: unread.join(", ") })
    : next.length
      ? ""
      : t("outline.empty");
  // Replacing an identical list would drop the click or the focus in progress.
  if (JSON.stringify(next) !== JSON.stringify(headings)) {
    headings = next;
    const list = $("outline-list");
    list.replaceChildren();
    const parents: { level: number; list: HTMLElement }[] = [{ level: -1, list }];
    for (const { level, title, path, line } of headings) {
      while (parents[parents.length - 1].level >= level) parents.pop();
      const item = document.createElement("li");
      const button = element("button", title || t("outline.untitled"));
      button.onclick = () => openFile(path, line);
      const children = document.createElement("ul");
      item.append(button, children);
      parents[parents.length - 1].list.append(item);
      parents.push({ level, list: children });
    }
    for (const empty of list.querySelectorAll("ul:empty")) empty.remove();
  }
  markSection();
}

/** The last section of the open file that starts before the cursor. */
function markSection() {
  const line = current ? view.state.doc.lineAt(view.state.selection.main.head).number : 0;
  let here = -1;
  headings.forEach((heading, i) => {
    if (heading.path === current?.path && heading.line <= line) here = i;
  });
  $("outline-list")
    .querySelectorAll("button")
    .forEach((button, i) => {
      if (i === here) button.setAttribute("aria-current", "location");
      else button.removeAttribute("aria-current");
    });
}

function focusOutline() {
  const list = $("outline-list");
  const target = list.querySelector<HTMLElement>("[aria-current]") ?? list.querySelector("button");
  if (target) return target.focus();
  $("outline-title").tabIndex = -1;
  $("outline-title").focus();
}

function updateShowInPdf() {
  $("pdf-show").hidden = !current || !preview.hasPdf;
}

function showInPdf() {
  if (!current || $("pdf-show").hidden || $("project").hidden || document.querySelector("dialog:modal")) return;
  search.close();
  view.focus();
  preview.reveal(current.path, view.state.doc.lineAt(view.state.selection.main.head).number);
}

/** Saves before going on with something the user asked for. */
const saveNow = async () => !current || current.flushPausing(preview);

/** Compiles what is on disk, so it saves first. `asked`: by the user, with the button or the keys. */
async function compile(asked = false) {
  clearTimeout(compileTimer);
  const file = current;
  if (!file || !(await file.flush())) return;
  // The flush above asks for a compilation too: this is the one.
  clearTimeout(compileTimer);
  changedSinceCompile = false;
  loadSymbols();
  await preview.compile(file.path, asked);
}

async function loadSymbols() {
  const request = ++symbolsRequest;
  const next = await invoke<Symbols>("project_symbols").catch(() => symbols);
  // A late answer may be about the project before.
  if (request !== symbolsRequest) return;
  symbols = next;
  updateOptions();
  scheduleOutline();
}

/** The whole line, or a part of it. */
function goToLine(number: number, from = 0, to = Infinity) {
  const { doc } = view.state;
  const line = doc.line(Math.max(1, Math.min(number, doc.lines)));
  const anchor = Math.min(line.from + from, line.to);
  view.dispatch({
    selection: { anchor, head: Math.min(line.from + to, line.to) },
    effects: EditorView.scrollIntoView(anchor, { y: "center" }),
  });
  view.focus();
}

function closeFile() {
  palette.close();
  current = undefined;
  $("others-here").textContent = "";
  $("editor").hidden = true;
  $("hint").hidden = false;
  say("");
  markCurrent($("files"));
  updateShowInPdf();
  updateOptions();
  scheduleOutline();
  preview.forget();
}

async function openFile(path: string, line?: number, from?: number, to?: number) {
  const request = ++lastRequest;
  // A jump from the PDF that is still on its way must not beat this click.
  preview.forget();
  if (line && path === current?.path) return goToLine(line, from, to);
  try {
    const text = await readFile(path);
    if (!(await saveNow())) return;
    // A later click wins over a slow file.
    if (request !== lastRequest || path === current?.path) return;
    showFile(path, text);
    view.focus();
    if (line) goToLine(line, from, to);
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
    const count = commentCounts.get(button.dataset.path!);
    if (count) button.dataset.comments = String(count);
    else delete button.dataset.comments;
    button.toggleAttribute("data-others", others.files.has(button.dataset.path!));
  }
}

function moreButton(path: string, isFolder: boolean) {
  const button = element("button", "⋯", "more");
  button.ariaLabel = t("files.actions", { file: nameOf(path) });
  button.title = button.ariaLabel;
  button.onclick = () => files.openItem(path, isFolder);
  return button;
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
      item.append(button, moreButton(path, false));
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
    item.append(details, moreButton(path, true));
    return item;
  });
  list.replaceChildren(...(await Promise.all(items)));
  markCurrent(list);
}

/** A project that is only here has nobody to sync with, so the bar offers to share it. */
async function refreshSharing() {
  const request = ++sharingRequest;
  const error = await invoke("sharing", { quiet: true }).then(() => null, (error: unknown) => error);
  if (request !== sharingRequest) return;
  // Without Git nothing is known to be shared.
  const alone = error === "no_shared" || needsPrograms(error);
  $("open-share").hidden = !alone;
  $("open-sync").hidden = alone;
}

async function refreshFiles() {
  loadSymbols();
  refreshSharing();
  await comments.refresh();
  const next = document.createElement("ul");
  next.id = "files";
  await fillList(next, "");
  // Replacing an identical list would drop the click or the focus in progress.
  if (next.outerHTML !== $("files").outerHTML) $("files").replaceWith(next);
  $("hint").textContent = t(next.children.length ? "editor.hint" : "editor.hintEmpty");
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

/** Comments not sent yet are in no file: only the user can give them up. */
async function leaveComments() {
  if (!comments.unsent) return true;
  return invoke<boolean>("confirm", {
    question: t("comments.unsentQuestion"),
    yes: t("comments.unsentLeave"),
    no: t("comments.unsentStay"),
  });
}

/** Forgets the old project. Nothing may wait before this: on disk the folder is already the new one. */
function showProject(name: string) {
  lastRequest++;
  openFolders.clear();
  clearTimeout(compileTimer);
  changedSinceCompile = false;
  preview.reset();
  closeFile();
  hideProblem();
  search.close();
  comments.reset();
  others.reset();
  share.reset();
  symbols = NO_SYMBOLS;
  symbolsRequest++;
  // Nothing of the old project may arrive late.
  clearTimeout(outlineTimer);
  outlineRequest++;
  hideOutline();
  $("project-name").textContent = name;
  $("start").hidden = true;
  $("project").hidden = false;
  $("files").replaceChildren();
}

async function openFolder() {
  // Blocked from the start: nothing else may resume the preview while the folder dialog is open.
  await blocking(async () => {
    try {
      if (!(await saveNow())) return;
      if (!(await leaveComments())) return;
      // No run, queued or new, may reach the new project with the permissions of the old one.
      await preview.pause();
      let name: string | null = null;
      try {
        name = await invoke<string | null>("open_folder");
      } catch (error) {
        preview.resume();
        // Not compile(): its save would hide the message of this error.
        if (current) preview.compile(current.path);
        throw error;
      }
      preview.resume();
      // The same project stays: what was cut short runs again.
      if (name === null) {
        compile();
        return;
      }
      showProject(name);
      await refreshFiles();
      others.refresh();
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

/** What the user is probably about to look for. */
function selectedText() {
  const { from, to } = view.state.selection.main;
  const text = view.state.sliceDoc(from, Math.min(to, from + 200));
  return current && text && !text.includes("\n") ? text : undefined;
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
      say(t("status.copySaved", { file: copy }));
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

/** Saves the open text and runs `work` while nothing reads the files. False if it cannot save. */
async function changing(work: () => Promise<void>) {
  if (!(await saveNow())) return false;
  clearTimeout(compileTimer);
  await preview.pause();
  try {
    await work();
  } finally {
    await replaced();
  }
  return true;
}

/** Follows a file or a folder that has another path now, or none. */
async function moved(from: string, to: string | undefined) {
  const follow = (path: string) => {
    if (path !== from && !path.startsWith(`${from}/`)) return path;
    return to === undefined ? undefined : to + path.slice(from.length);
  };
  for (const folder of [...openFolders]) {
    const next = follow(folder);
    if (next === folder) continue;
    openFolders.delete(folder);
    if (next) openFolders.add(next);
  }
  if (to === undefined && preview.main && follow(preview.main) === undefined) preview.reset();
  if (!current) return;
  const path = follow(current.path);
  if (path === undefined) closeFile();
  else if (path !== current.path) {
    comments.moved(current.path, path);
    showFile(path, current.text, view.state.selection.main.head);
  }
}

async function created(path: string, isFolder: boolean) {
  for (let folder = isFolder ? path : up(path); folder; folder = up(folder)) openFolders.add(folder);
  await refreshFiles().catch(showProblem);
  if (!isFolder) await openFile(path);
}

/** Shows where the project still uses the old name: only the user can tell if it is that file. */
async function renamed(from: string, to: string, isFolder: boolean) {
  const folder = up(preview.main || from);
  const written = (path: string) => {
    const name = fromFolder(folder, path);
    return `{${isFolder ? `${name}/` : name.replace(/\.(tex|bib|png|jpe?g|pdf|eps)$/i, "")}`;
  };
  const query = written(from);
  const found = await invoke<{ total: number }>("search_project", { query, matchCase: true }).catch(() => undefined);
  if (found?.total) openSearch(query, written(to), t("files.oldName", { n: String(found.total) }));
}

const comments = new Comments({
  view: () => view,
  path: () => current?.path,
  showProblem,
  counted: (files, resolved, unread) => {
    commentCounts = files;
    markCurrent($("files"));
    $("resolved").hidden = !resolved;
    $("comments-names").hidden = !files.size && !resolved;
    $("resolved").textContent = t("comments.resolved", { n: String(resolved) });
    $("comments-unread").textContent = unread.length ? t("comments.unread", { files: unread.join(", ") }) : "";
  },
});
$("resolved").onclick = () => ($("resolved").ariaPressed = String(comments.toggleResolved()));

const search = new ProjectSearch({
  openAt: openFile,
  changing,
  flush: saveNow,
  // A panel closes after the other one has taken the focus: it must not steal it.
  focusText: () => current && !palette.isOpen && view.focus(),
});
const palette = new Palette({
  view,
  focusText: () => current && !$<HTMLDialogElement>("search-panel").open && view.focus(),
});
function openSearch(query?: string, replacement?: string, note?: string) {
  palette.close();
  search.open(query, replacement, note);
}
// Before the listener of the search itself.
$("open-search").addEventListener("click", () => palette.close(), true);

function openPalette() {
  if ($("project").hidden || !current || !spellable(current.path) || document.querySelector("dialog:modal")) return;
  search.close();
  palette.open();
}
$("open-palette").onclick = openPalette;

const others: Others = new Others({
  view: () => view,
  file: () => current,
  blocked: () => document.body.inert,
  listed: (files, more) => {
    const notes = files.length ? [t("others.files", { files: shortList(files) })] : [];
    if (more) notes.push(t("others.more"));
    $("others-files").textContent = notes.join("\n");
    $("others-seen").hidden = !notes.length;
    markCurrent($("files"));
  },
  here: (text) => {
    // A live region: written again, it is read again.
    if ($("others-here").textContent !== text) $("others-here").textContent = text;
  },
});
$("others-seen").onclick = async () => {
  try {
    await invoke("others_seen");
    await others.refresh();
  } catch (error) {
    showProblem(error);
  }
};
const files = new Files({
  folder: () => up(current?.path ?? ""),
  folders: () => symbols.folders,
  changing,
  showProblem,
  created,
  moved,
  renamed,
});

/** Shows what is on disk after an operation that changes files. */
async function replaced() {
  const file = current;
  preview.resume();
  // From the first screen, a download that fails leaves no project.
  if ($("project").hidden) return;
  await refreshFiles().catch(showProblem);
  if (!file) return others.refresh();
  const text = await readFile(file.path).catch(() => undefined);
  if (text === undefined) closeFile();
  else if (text !== file.saved) showFile(file.path, text);
  if (current) compile();
  others.refresh();
}

const setup: Setup = new Setup({
  view,
  file: () => current,
  documents: () => symbols.documents,
  shown: (): string => preview.main,
  show: showFile,
  read: readFile,
  write: writeFile,
  hold: () => {
    lastRequest++;
    clearTimeout(compileTimer);
    return preview.pause();
  },
  release: () => preview.resume(),
  replaced,
  compile,
});

const settings = new Settings(() => compile());

const sync = new Sync({
  flush: saveNow,
  changing,
  say,
  share: () => share.open(),
  invite: () => invite.open(),
});

const invite = new Invite({ name: () => $("project-name").textContent! });

const share = new Share({
  name: () => $("project-name").textContent!,
  flush: saveNow,
  changing,
  invite: (place) => invite.open(place),
  sync: () => sync.open(),
});

new Shared({
  flush: async () => !current || current.flush(),
  leaveComments,
  changing,
  opened: showProject,
  say,
});

new NewProject({
  flush: async () => !current || current.flush(),
  leaveComments,
  changing,
  opened: showProject,
  open: openFile,
  say,
});

new Versions({
  name: () => $("project-name").textContent!,
  flush: saveNow,
  pause: () => {
    clearTimeout(compileTimer);
    return preview.pause();
  },
  replaced,
  say,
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
  button.onclick = () => {
    // Its problems are shown in the window behind.
    button.closest("dialog")?.close();
    openFolder();
  };
}
for (const button of document.querySelectorAll<HTMLElement>("dialog [data-close]")) {
  button.onclick = () => button.closest("dialog")!.close();
}
$("save-copy").onclick = saveCopy;
$("discard").onclick = discard;
$("pdf-compile").onclick = () => compile(true);
$("pdf-show").onclick = showInPdf;
$("spelling").onclick = () => {
  toggleSpelling(view);
  updateOptions();
};

window.addEventListener("focus", refresh);
window.addEventListener("keydown", (event) => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
  const inside = event.target instanceof Element && event.target.closest(".cm-content, .cm-panels");
  if (event.key.toLowerCase() === "f" && (event.shiftKey || !inside)) {
    // Otherwise the browser opens a search bar of its own.
    event.preventDefault();
    event.stopPropagation();
    if ($("project").hidden || document.querySelector("dialog:modal")) return;
    if (event.shiftKey) openSearch(selectedText());
    else if (current) openSearchPanel(view);
  } else if (event.shiftKey && event.key.toLowerCase() === "m") {
    event.preventDefault();
    event.stopPropagation();
    openPalette();
  } else if (event.shiftKey && event.key.toLowerCase() === "o") {
    event.preventDefault();
    event.stopPropagation();
    if (!$("project").hidden && !$("outline").hidden && !document.querySelector("dialog:modal")) focusOutline();
  } else if (event.key === ",") {
    event.preventDefault();
    event.stopPropagation();
    settings.open();
  } else if (event.key.toLowerCase() === "s") {
    event.preventDefault();
    current?.flush();
  } else if (event.key === "Enter") {
    event.preventDefault();
    event.stopPropagation();
    if (!event.shiftKey) compile(true);
    else if (!event.repeat) showInPdf();
  }
}, true); // Before the editor, where Ctrl+Enter adds a line.
// Reloading the page (F5) would drop the text typed in the last second.
window.addEventListener("beforeunload", (event) => {
  if (!current || current.clean) return;
  current.flush();
  event.preventDefault();
});
getCurrentWindow().onCloseRequested(async (event) => {
  if (!(await saveNow()) || !(await leaveComments())) event.preventDefault();
});
startTheme(view);
// A restart does not ask the window first: everything is saved here, as on closing.
startUpdates(async (install) => {
  if (!(await leaveComments())) return;
  await blocking(async () => {
    await changing(() => install(saveNow));
  });
});
startPrograms(() => {
  if (!$("project").hidden) refreshSharing();
});
