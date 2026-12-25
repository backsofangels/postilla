export const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

/** Blocks typing and clicks while the text on screen is about to be replaced. */
export async function blocking(work: () => Promise<void>) {
  document.body.inert = true;
  try {
    await work();
  } finally {
    document.body.inert = false;
  }
}

/**
 * Nothing can be clicked, not even Esc, until the operation of this dialog ends.
 * `content` is the part to block, when a button of the dialog must go on working.
 */
export async function busy(dialog: HTMLDialogElement, work: () => Promise<void>, content: HTMLElement = dialog) {
  if (document.body.inert) return;
  const focused = document.activeElement as HTMLElement | null;
  const stay = (event: Event) => event.preventDefault();
  dialog.addEventListener("cancel", stay);
  // A second Esc closes the dialog even if the first was refused.
  dialog.setAttribute("closedby", "none");
  dialog.ariaBusy = "true";
  // An open dialog does not follow the inert body.
  content.inert = true;
  try {
    await blocking(work);
  } finally {
    dialog.removeEventListener("cancel", stay);
    dialog.removeAttribute("closedby");
    dialog.ariaBusy = "false";
    content.inert = false;
    if (dialog.open) focused?.focus();
  }
}

const HIDDEN = /(?![\t\n\r])(?!(?<=\p{Extended_Pictographic})\uFE0F)(?!(?<=[\p{Extended_Pictographic}\uFE0F])\u200D(?=\p{Extended_Pictographic}))[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]/gu;

/** Invisible and direction characters written as their code, so that they cannot change what is read. */
export function visible(text: string): string {
  return text.replace(HIDDEN, (sign) => `[U+${sign.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}]`);
}

export function element<K extends keyof HTMLElementTagNameMap>(tag: K, text = "", className = "") {
  const created = document.createElement(tag);
  created.textContent = text;
  created.className = className;
  return created;
}

/** False if the computer does not allow it. Call it before any wait, or the click no longer counts. */
export async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
