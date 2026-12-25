import { Compartment, type Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";

const KEY = "postilla.theme";
const compartment = new Compartment();

type Choice = "system" | "light" | "dark";

const choiceOf = (value: string | null): Choice => (value === "light" || value === "dark" ? value : "system");

const isDark = () => document.documentElement.dataset.theme === "dark";

/** For the state of every file: CodeMirror has its own dark styles. */
export const themed = (): Extension => compartment.of(EditorView.darkTheme.of(isDark()));

/** Call once. The view is the one that shows the files. */
export function startTheme(view: EditorView): void {
  const system = matchMedia("(prefers-color-scheme: dark)");
  const selects = [...document.querySelectorAll<HTMLSelectElement>("#theme, #theme-start")];
  let choice = choiceOf(localStorage.getItem(KEY));

  function apply() {
    const dark = choice === "dark" || (choice === "system" && system.matches);
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    for (const select of selects) select.value = choice;
    view.dispatch({ effects: compartment.reconfigure(EditorView.darkTheme.of(dark)) });
  }

  for (const select of selects) {
    select.addEventListener("change", () => {
      choice = choiceOf(select.value);
      localStorage.setItem(KEY, choice);
      apply();
    });
  }
  system.addEventListener("change", apply);
  apply();
}
