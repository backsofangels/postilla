import {
  autocompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
  insertCompletionText,
  startCompletion,
} from "@codemirror/autocomplete";
import { EditorSelection } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";

/** What the project defines, collected by the Rust side. */
export interface Symbols {
  labels: { name: string; path: string }[];
  citations: { key: string; author: string; title: string; year: string }[];
  commands: string[];
  environments: string[];
  files: string[];
  folders: string[];
  /** The .tex files that are whole documents. */
  documents: string[];
}

export const NO_SYMBOLS: Symbols = { labels: [], citations: [], commands: [], environments: [], files: [], folders: [], documents: [] };

/** `|` is where the cursor goes. */
const COMMANDS = `
\\documentclass{|} \\usepackage{|} \\title{|} \\author{|} \\date{|} \\maketitle \\tableofcontents \\appendix
\\part{|} \\chapter{|} \\section{|} \\subsection{|} \\subsubsection{|} \\paragraph{|} \\label{|}
\\ref{|} \\eqref{|} \\pageref{|} \\autoref{|} \\cref{|} \\Cref{|} \\nameref{|} \\hyperref[|]{}
\\cite{|} \\citep{|} \\citet{|} \\textcite{|} \\parencite{|} \\autocite{|} \\footcite{|} \\citeauthor{|} \\citeyear{|} \\nocite{|}
\\bibliography{|} \\bibliographystyle{|} \\addbibresource{|} \\printbibliography
\\input{|} \\include{|} \\includeonly{|} \\includegraphics[width=\\linewidth]{|} \\caption{|} \\centering
\\begin{|} \\end{|} \\item \\footnote{|} \\url{|} \\href{|}{}
\\textbf{|} \\textit{|} \\emph{|} \\underline{|} \\texttt{|} \\textsc{|} \\textsf{|} \\textrm{|} \\enquote{|}
\\tiny \\scriptsize \\footnotesize \\small \\normalsize \\large \\Large \\LARGE \\huge \\Huge
\\newpage \\clearpage \\pagebreak \\linebreak \\noindent \\hspace{|} \\vspace{|} \\hfill \\vfill \\smallskip \\medskip \\bigskip
\\newcommand{|}{} \\renewcommand{|}{} \\newenvironment{|}{}{} \\newtheorem{|}{} \\DeclareMathOperator{|}{}
\\hline \\toprule \\midrule \\bottomrule \\cmidrule{|} \\multicolumn{|}{}{} \\multirow{|}{}{} \\linewidth \\textwidth
\\frac{|}{} \\dfrac{|}{} \\tfrac{|}{} \\sqrt{|} \\binom{|}{} \\sum \\prod \\int \\iint \\oint \\lim \\max \\min \\sup \\inf \\log \\ln \\exp \\sin \\cos \\tan \\det \\dim \\ker \\gcd
\\left \\right \\big \\Big \\bigg \\Bigg \\text{|} \\mathbf{|} \\mathbb{|} \\mathcal{|} \\mathrm{|} \\mathit{|} \\mathfrak{|} \\boldsymbol{|} \\operatorname{|}
\\hat{|} \\bar{|} \\tilde{|} \\vec{|} \\dot{|} \\ddot{|} \\overline{|} \\widehat{|} \\widetilde{|} \\overbrace{|} \\underbrace{|}
\\alpha \\beta \\gamma \\delta \\epsilon \\varepsilon \\zeta \\eta \\theta \\vartheta \\iota \\kappa \\lambda \\mu \\nu \\xi \\pi \\rho \\sigma \\tau \\upsilon \\phi \\varphi \\chi \\psi \\omega
\\Gamma \\Delta \\Theta \\Lambda \\Xi \\Pi \\Sigma \\Upsilon \\Phi \\Psi \\Omega
\\infty \\partial \\nabla \\forall \\exists \\neg \\in \\notin \\subset \\subseteq \\cup \\cap \\setminus \\emptyset \\varnothing
\\leq \\geq \\neq \\approx \\equiv \\sim \\simeq \\cong \\propto \\ll \\gg \\pm \\mp \\times \\cdot \\div \\ast \\star \\circ \\oplus \\otimes
\\to \\rightarrow \\leftarrow \\Rightarrow \\Leftarrow \\Leftrightarrow \\iff \\implies \\mapsto \\longrightarrow \\uparrow \\downarrow
\\ldots \\cdots \\vdots \\ddots \\dots \\quad \\qquad \\langle \\rangle \\lfloor \\rfloor \\lceil \\rceil \\mid \\parallel \\perp \\ell \\hbar \\Re \\Im
`.trim().split(/\s+/);

const ENVIRONMENTS = `document abstract itemize enumerate description figure figure* table table* tabular tabularx
equation equation* align align* gather gather* multline multline* split cases matrix pmatrix bmatrix vmatrix array
center flushleft flushright quote quotation verbatim lstlisting minted minipage theorem lemma proof definition remark
corollary proposition example tikzpicture thebibliography frame columns column block algorithm algorithmic subequations`.split(/\s+/);

/** Commands whose argument has suggestions of its own. */
const CITE = /\\[a-zA-Z]*cite[a-zA-Z]*\*?\s*(?:\[[^\]]*\]\s*){0,2}\{([^{}]*)$/;
const REF = /\\(?:(?!href)[a-zA-Z]*ref\*?\s*\{|hyperref\s*\[)([^{}[\]]*)$/;
const FILE = /\\(input|include|includeonly|subfile|includegraphics|bibliography|addbibresource)\*?\s*(?:\[[^\]]*\]\s*)?\{([^{}]*)$/;
const ENVIRONMENT = /\\(begin|end)\s*\{([a-zA-Z*]*)$/;
/** An odd number of backslashes: \\ is a new line. */
const COMMAND = /(?<!\\)(?:\\\\)*(\\[a-zA-Z]*)$/;

const MAX_BEFORE = 2000;

function insert(text: string, again: boolean) {
  return (view: EditorView, _: Completion, from: number, to: number) => {
    const cursor = text.indexOf("|");
    // The argument is already there when the user only changes the command.
    const argument = view.state.sliceDoc(to, to + 1);
    const plain = /[{[]/.test(argument) ? text.replace(/[[{].*$/, "") : text.replace("|", "");
    const at = cursor < 0 || plain.length <= cursor ? plain.length : cursor;
    view.dispatch({
      ...insertCompletionText(view.state, plain, from, to),
      selection: EditorSelection.cursor(from + at),
    });
    if (again && at < plain.length) startCompletion(view);
  };
}

const known: Completion[] = COMMANDS.map((text) => ({
  label: text.replace(/[[{].*$/, ""),
  type: "keyword",
  apply: insert(text, CITE.test(text.replace(/\|.*$/, "")) || /^\\(\w*ref|input|include\w*|begin|end|bibliography|addbibresource)\b/.test(text)),
}));

/** The environment that is open just before the cursor. */
export function openEnvironment(before: string): string | undefined {
  const open: string[] = [];
  for (const [, kind, name] of before.replace(/(^|[^\\])%.*$/gm, "$1").matchAll(/\\(begin|end)\s*\{([^{}]*)\}/g)) {
    if (kind === "begin") open.push(name);
    else if (open[open.length - 1] === name) open.pop();
  }
  return open[open.length - 1];
}

/** The path LaTeX expects: counted from the folder of the main document. */
export function fromFolder(folder: string, path: string): string {
  const base = folder ? folder.split("/") : [];
  const parts = path.split("/");
  while (base.length && base[0] === parts[0]) {
    base.shift();
    parts.shift();
  }
  return "../".repeat(base.length) + parts.join("/");
}

export function complete(context: CompletionContext, symbols: Symbols, mainFolder: string): CompletionResult | null {
  const { state, pos } = context;
  const line = state.doc.lineAt(pos);
  const before = state.sliceDoc(Math.max(line.from, pos - MAX_BEFORE), pos);
  if (/(?:^|[^\\])(?:\\\\)*%/.test(before)) return null;

  /** Suggestions for the last of several values divided by commas, wherever the words are found. */
  const among = (typed: string, options: Completion[], text = (o: Completion) => o.label): CompletionResult | null => {
    const last = typed.slice(typed.lastIndexOf(",") + 1).trimStart();
    const words = last.toLowerCase().split(/\s+/).filter(Boolean);
    const found = options.filter((option) => words.every((word) => text(option).toLowerCase().includes(word)));
    return found.length ? { from: pos - last.length, options: found.slice(0, 200), filter: false } : null;
  };

  const cite = CITE.exec(before);
  if (cite) {
    const options = symbols.citations.map(({ key, author, title, year }) => ({
      label: key,
      type: "text",
      detail: [author.split(" and ")[0], year].filter(Boolean).join(", "),
      info: title || undefined,
      search: `${key} ${author} ${title} ${year}`,
    }));
    return among(cite[1], options, (option) => (option as (typeof options)[0]).search);
  }

  const ref = REF.exec(before);
  if (ref) {
    // The open file can have labels that are not on disk yet.
    const names = new Map(symbols.labels.map(({ name, path }) => [name, path]));
    for (const [, name] of state.doc.toString().matchAll(/\\label\s*\{([^{}#]+)\}/g)) if (!names.has(name)) names.set(name, "");
    return among(ref[1], [...names].map(([label, detail]) => ({ label, detail, type: "constant" })));
  }

  const file = FILE.exec(before);
  if (file) {
    const kind = file[1] === "includegraphics" ? /\.(png|jpe?g|pdf|eps)$/i : /bib/.test(file[1]) ? /\.bib$/i : /\.tex$/i;
    const bare = !/^(includegraphics|addbibresource)$/.test(file[1]);
    const paths = symbols.files.filter((path) => kind.test(path)).map((path) => fromFolder(mainFolder, path));
    return among(file[2], paths.map((path) => ({ label: bare ? path.replace(/\.\w+$/, "") : path, type: "text" })));
  }

  const environment = ENVIRONMENT.exec(before);
  if (environment) {
    const [, kind, typed] = environment;
    const from = pos - typed.length;
    if (kind === "end") {
      const open = openEnvironment(state.sliceDoc(0, line.from + before.lastIndexOf("\\end")));
      if (!open || open === typed) return null;
      return { from, options: [{ label: open, type: "type", apply: closing(open) }] };
    }
    const names = [...new Set([...symbols.environments, ...ENVIRONMENTS])];
    return { from, options: names.map((label) => ({ label, type: "type", apply: withEnd(label) })) };
  }

  const command = COMMAND.exec(before);
  if (!command) return null;
  const typed = command[1];
  const options = [...known, ...symbols.commands.map((name) => ({ label: `\\${name}`, type: "function" }))];
  // A complete command needs no help, and Enter after \item must start a new line.
  if (!context.explicit && options.some((option) => option.label === typed)) return null;
  return { from: pos - typed.length, options };
}

function closing(name: string) {
  return (view: EditorView, _: Completion, from: number, to: number) => {
    const closed = view.state.sliceDoc(to, to + 1) === "}";
    view.dispatch({
      ...insertCompletionText(view.state, `${name}}`, from, closed ? to + 1 : to),
      selection: EditorSelection.cursor(from + name.length + 1),
    });
  };
}

/** Writes the end too, unless the text goes on after the cursor. */
function withEnd(name: string) {
  return (view: EditorView, option: Completion, from: number, to: number) => {
    const line = view.state.doc.lineAt(to);
    const rest = view.state.sliceDoc(to, line.to).replace(/^\}/, "");
    if (rest.trim()) return closing(name)(view, option, from, to);
    const margin = /^\s*/.exec(line.text)![0];
    const start = `${name}}\n${margin}  `;
    view.dispatch({
      ...insertCompletionText(view.state, `${start}\n${margin}\\end{${name}}`, from, line.to),
      selection: EditorSelection.cursor(from + start.length),
    });
  };
}

export const suggestions = (symbols: () => Symbols, mainFolder: () => string) =>
  autocompletion({ override: [(context) => refreshed(context, symbols, mainFolder)], icons: false });

/** Follows the typing at once: a list that is made again ignores Enter for a moment. */
function refreshed(context: CompletionContext, symbols: () => Symbols, mainFolder: () => string): CompletionResult | null {
  const result = complete(context, symbols(), mainFolder());
  return result && { ...result, update: (_, _from, _to, next) => refreshed(next, symbols, mainFolder) };
}
