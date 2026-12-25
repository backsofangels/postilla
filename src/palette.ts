import type { EditorState, TransactionSpec } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import { t } from "./i18n";
import { plainMath } from "./prose";
import { $, element } from "./window";

export interface MathSymbol {
  /** `|` is where the cursor goes. */
  insert: string;
  glyph: string;
  package?: string;
}

/** `command glyph`, or a command alone when it has no glyph of its own. */
const list = (text: string, needs?: string): MathSymbol[] =>
  text
    .trim()
    .split(/\s*\n\s*/)
    .map((line) => {
      const [insert, glyph] = line.split("  ");
      return { insert, glyph, ...(needs && { package: needs }) };
    });

/** One per pair of words. */
const pairs = (text: string, needs?: string) => list(text.trim().replace(/(\S+) (\S+)\s*/g, "$1  $2\n"), needs);

export const GROUPS: Record<string, MathSymbol[]> = {
  greek: pairs(`\\alpha α \\beta β \\gamma γ \\delta δ \\epsilon ϵ \\varepsilon ε \\zeta ζ \\eta η \\theta θ \\vartheta ϑ
    \\iota ι \\kappa κ \\lambda λ \\mu μ \\nu ν \\xi ξ \\pi π \\rho ρ \\sigma σ \\tau τ \\upsilon υ \\phi ϕ \\varphi φ \\chi χ
    \\psi ψ \\omega ω \\Gamma Γ \\Delta Δ \\Theta Θ \\Lambda Λ \\Xi Ξ \\Pi Π \\Sigma Σ \\Upsilon Υ \\Phi Φ \\Psi Ψ \\Omega Ω`),
  operators: [
    ...pairs(`\\pm ± \\mp ∓ \\times × \\div ÷ \\cdot ⋅ \\ast ∗ \\star ⋆ \\circ ∘ \\oplus ⊕ \\otimes ⊗ \\sum ∑ \\prod ∏
      \\int ∫ \\oint ∮ \\partial ∂ \\nabla ∇ \\infty ∞`),
    ...pairs(`\\iint ∬ \\iiint ∭`, "amsmath"),
  ],
  relations: [
    ...pairs(`\\leq ≤ \\geq ≥ \\neq ≠ \\approx ≈ \\equiv ≡ \\sim ∼ \\simeq ≃ \\cong ≅ \\propto ∝ \\ll ≪ \\gg ≫ \\mid ∣
      \\parallel ∥ \\perp ⊥`),
    ...pairs(`\\leqslant ⩽ \\geqslant ⩾ \\lesssim ≲ \\gtrsim ≳ \\triangleq ≜`, "amssymb"),
  ],
  arrows: [
    ...pairs(`\\to → \\leftarrow ← \\leftrightarrow ↔ \\Rightarrow ⇒ \\Leftarrow ⇐ \\Leftrightarrow ⇔ \\iff ⟺
    \\mapsto ↦ \\longrightarrow ⟶ \\uparrow ↑ \\downarrow ↓`),
    ...pairs(`\\implies ⟹`, "amsmath"),
  ],
  sets: [
    ...pairs(`\\in ∈ \\notin ∉ \\subset ⊂ \\subseteq ⊆ \\supset ⊃ \\supseteq ⊇ \\cup ∪ \\cap ∩ \\setminus ∖ \\emptyset ∅
      \\forall ∀ \\exists ∃ \\neg ¬ \\land ∧ \\lor ∨`),
    ...pairs(`\\varnothing ∅ \\nexists ∄ \\mathbb{R} ℝ \\mathbb{N} ℕ \\mathbb{Z} ℤ \\mathbb{Q} ℚ \\mathbb{C} ℂ`, "amssymb"),
  ],
  structures: [
    ...list(`
      \\frac{|}{}  a/b
      \\sqrt{|}  √
      ^{|}  xⁿ
      _{|}  xₙ
      \\hat{|}  x̂
      \\bar{|}  x̄
      \\tilde{|}  x̃
      \\vec{|}  x⃗
      \\dot{|}  ẋ
      \\overline{|}  ‾
      \\left( | \\right)  ( )`),
    ...list(
      `
      \\binom{|}{}  (ⁿₖ)
      \\text{|}  abc
      \\begin{pmatrix} | \\end{pmatrix}  (▦)
      \\begin{bmatrix} | \\end{bmatrix}  [▦]
      \\begin{cases} | \\end{cases}  {▤`,
      "amsmath",
    ),
  ],
};

/** The groups are searched all together. */
export function found(group: string, filter: string): MathSymbol[] {
  const words = filter.trim().toLowerCase();
  if (!words) return GROUPS[group] ?? [];
  return Object.values(GROUPS)
    .flat()
    .filter(({ insert, glyph }) => insert.toLowerCase().includes(words) || glyph === words);
}

/** Writes the symbol at the cursor, with the `$` it needs. */
export function insertion(state: EditorState, symbol: string): TransactionSpec {
  let { from, to } = state.selection.main;
  const text = state.doc.sliceString(0, undefined, "\n");
  let wrap = plainMath(text, from);
  // Just after `$a$` the formula goes on: two formulas side by side would read as `$$`.
  const joined = wrap && from === to && /[^\\$]\$$/.test(text.slice(0, from)) && !plainMath(text, from - 1);
  if (joined) {
    from = to = from - 1;
    wrap = false;
  }
  let selected = state.sliceDoc(from, to);
  // A formula selected with its `$` must not get a second pair.
  if (wrap) selected = selected.replace(/^\$([^$]+)\$$/, "$1");
  const slot = symbol.indexOf("|");
  let body = slot < 0 ? symbol : symbol.slice(0, slot) + selected + symbol.slice(slot + 1);
  if (!wrap && /\\[a-zA-Z]+$/.test(body)) body += " ";
  let cursor = body.length;
  if (slot >= 0 && !selected) cursor = slot;
  // With the selection in the first argument, the cursor goes to the next one.
  else if (slot >= 0 && body.includes("{}")) cursor = body.indexOf("{}") + 1;
  let insert = body;
  if (wrap) {
    insert = `$${body}$${text[to] === "$" ? " " : ""}`;
    cursor = cursor === body.length ? body.length + 2 : cursor + 1;
  } else if (joined && cursor === body.length) cursor++;
  return {
    changes: { from, to, insert: state.toText(insert) },
    selection: { anchor: from + cursor },
    scrollIntoView: true,
    userEvent: "input",
  };
}

interface Project {
  view: EditorView;
  focusText: () => void;
}

/** The panel of symbols, beside the text that stays in view. */
export class Palette {
  #panel = $<HTMLDialogElement>("palette");
  #filter = $<HTMLInputElement>("palette-filter");
  #group = $<HTMLSelectElement>("palette-groups");
  #grid = $("palette-grid");

  constructor(private project: Project) {
    this.#filter.oninput = () => this.#show();
    this.#group.onchange = () => {
      // With a filter the group would not count.
      this.#filter.value = "";
      this.#show();
    };
    this.#grid.role = "group";
    this.#grid.setAttribute("aria-labelledby", "palette-title");
    this.#grid.onkeydown = (event) => this.#key(event);
    this.#panel.onclose = () => this.project.focusText();
    this.#panel.onkeydown = (event) => {
      if (event.key === "Escape") this.#panel.close();
    };
    this.#show();
  }

  open() {
    if (!this.#panel.open) this.#panel.show();
    this.#filter.focus();
    this.#filter.select();
  }

  get isOpen() {
    return this.#panel.open;
  }

  close() {
    this.#panel.close();
  }

  #show() {
    const symbols = found(this.#group.value, this.#filter.value);
    this.#grid.replaceChildren(
      ...symbols.map((symbol, i) => {
        const name = symbol.insert.replace("|", "");
        const button = element("button", symbol.glyph);
        button.type = "button";
        button.title = button.ariaLabel = name;
        button.tabIndex = i ? -1 : 0;
        button.onfocus = () => {
          // One tab stop, wherever the focus came from.
          for (const other of this.#grid.querySelectorAll("button")) other.tabIndex = other === button ? 0 : -1;
          $("palette-note").textContent = symbol.package ? t("palette.needs", { name, package: symbol.package }) : "";
        };
        button.onclick = (event) => this.#insert(symbol, event.shiftKey);
        button.onkeydown = (event) => {
          if (event.key !== "Enter" || event.ctrlKey || event.metaKey) return;
          // Otherwise it clicks too.
          event.preventDefault();
          this.#insert(symbol, event.shiftKey);
        };
        return button;
      }),
    );
    $("palette-note").textContent = symbols.length ? "" : t("palette.none");
  }

  #insert(symbol: MathSymbol, stay: boolean) {
    const { view } = this.project;
    view.dispatch(insertion(view.state, symbol.insert));
    // The panel stays open, so what a package asks for can still be read.
    if (!stay) view.focus();
  }

  #key(event: KeyboardEvent) {
    const buttons = [...this.#grid.querySelectorAll("button")];
    const at = buttons.indexOf(event.target as HTMLButtonElement);
    if (at < 0) return;
    // How many fit in a row depends on the window.
    const columns = buttons.filter((button) => button.offsetTop === buttons[0].offsetTop).length;
    const next = {
      ArrowLeft: at - 1,
      ArrowRight: at + 1,
      ArrowUp: at - columns,
      ArrowDown: at + columns,
      Home: 0,
      End: buttons.length - 1,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    buttons[next]?.focus();
  }
}
