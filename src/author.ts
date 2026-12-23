import { $ } from "./window";

export interface Author {
  name: string;
  email: string;
}

/** The answer, kept while the window is open: without a history there is nowhere to write it. */
let known: Author | null = null;

/** Runs `work`, asking who the user is only if Git does not know. False if the user gives up. */
export async function withAuthor(work: (author: Author | null) => Promise<unknown>) {
  for (let author: Author | null = null; ; ) {
    try {
      await work(author);
      return true;
    } catch (error) {
      if (error !== "no_author") throw error;
      // Once is enough, unless the answer was not a good one.
      author = known !== author ? known : await askAuthor();
      if (!author) return false;
      known = author;
    }
  }
}

function askAuthor() {
  const dialog = $<HTMLDialogElement>("author");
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
