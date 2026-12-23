import { $ } from "./window";

export interface Author {
  name: string;
  email: string;
}

/** Runs `work`, asking who the user is only if Git does not know. False if the user gives up. */
export async function withAuthor(work: (author: Author | null) => Promise<unknown>) {
  for (let author: Author | null = null; ; ) {
    try {
      await work(author);
      return true;
    } catch (error) {
      if (error !== "no_author") throw error;
      author = await askAuthor();
      if (!author) return false;
    }
  }
}

function askAuthor() {
  const dialog = $<HTMLDialogElement>("author");
  return new Promise<Author | null>((resolve) => {
    let author: Author | null = null;
    $("author-form").onsubmit = (event) => {
      event.preventDefault();
      author = { name: $<HTMLInputElement>("author-name").value, email: $<HTMLInputElement>("author-email").value };
      dialog.close();
    };
    dialog.onclose = () => {
      document.body.inert = true;
      resolve(author);
    };
    // The question comes in the middle of an operation that blocks the window.
    document.body.inert = false;
    dialog.showModal();
  });
}
