import { invoke } from "@tauri-apps/api/core";
import { $ } from "./window";

export interface Author {
  name: string;
  email: string;
}

/** The last answer, only to fill the dialog in: it can belong to another project, so it is never used unseen. */
let known: Author | null = null;

/** Runs `work`, asking who the user is only if Git does not know. False if the user gives up. */
export async function withAuthor(work: (author: Author | null) => Promise<unknown>) {
  for (let author: Author | null = null; ; ) {
    try {
      await work(author);
      return true;
    } catch (error) {
      if (error !== "no_author") throw error;
      // The identity the folder already has comes first: it must not be replaced unseen.
      author = await askAuthor(author ?? (await invoke<Author | null>("proposed_author")) ?? known);
      if (!author) return false;
      known = author;
    }
  }
}

function askAuthor(prefill: Author | null) {
  const dialog = $<HTMLDialogElement>("author");
  $<HTMLInputElement>("author-name").value = prefill?.name ?? "";
  $<HTMLInputElement>("author-email").value = prefill?.email ?? "";
  return new Promise<Author | null>((resolve) => {
    let author: Author | null = null;
    // The question can come in the middle of an operation that blocks the window.
    const blocked = document.body.inert;
    $("author-form").onsubmit = (event) => {
      event.preventDefault();
      author = { name: $<HTMLInputElement>("author-name").value, email: $<HTMLInputElement>("author-email").value };
      dialog.close();
    };
    dialog.onclose = () => {
      document.body.inert = blocked;
      resolve(author);
    };
    document.body.inert = false;
    dialog.showModal();
  });
}
