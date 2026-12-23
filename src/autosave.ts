type Write = (path: string, text: string, expected: string) => Promise<void>;
type Report = (result: "saving" | "saved" | { error: unknown }) => void;

const DELAY = 1000;

/**
 * Keeps one open file saved. It holds its own text instead of reading the
 * editor, so a late save can never write one file's text into another.
 */
export class Autosave {
  #saved: string;
  #text: () => string;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #queue = Promise.resolve(true);

  constructor(
    readonly path: string,
    text: string,
    private write: Write,
    private report: Report,
  ) {
    this.#saved = text;
    this.#text = () => text;
  }

  /** The text on disk, as far as we know. */
  get saved() {
    return this.#saved;
  }

  get text() {
    return this.#text();
  }

  get clean() {
    return this.text === this.#saved;
  }

  changed(text: () => string) {
    this.#text = text;
    this.report("saving");
    this.#timer ??= setTimeout(() => this.flush(), DELAY);
  }

  /** Saves now, one write at a time. False if some text is still not on disk. */
  flush(): Promise<boolean> {
    this.#stopTimer();
    this.#queue = this.#queue.then(() => this.#save());
    return this.#queue;
  }

  discard() {
    this.#stopTimer();
    const saved = this.#saved;
    this.#text = () => saved;
  }

  #stopTimer() {
    clearTimeout(this.#timer);
    this.#timer = undefined;
  }

  async #save() {
    // Loops because the user can type during a write.
    for (let text = this.text; text !== this.#saved; text = this.text) {
      try {
        await this.write(this.path, text, this.#saved);
      } catch (error) {
        this.report({ error });
        return false;
      }
      this.#saved = text;
    }
    this.report("saved");
    return true;
  }
}
