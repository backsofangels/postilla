import type { Key } from "./i18n";

/** Something LaTeX said, with the sentence that explains it. */
export interface Problem {
  key: Key;
  /** The command, file or package the sentence is about. */
  name: string;
  /** Relative to the folder of the compiled document. Empty if LaTeX does not say it. */
  file: string;
  line: number;
  /** The words of LaTeX, for those who know them. */
  original: string;
  /** A notice does not prevent the PDF. */
  notice: boolean;
}

const RULES: [RegExp, Key][] = [
  [/File [`'].+?-eps-converted-to\.pdf' not found/, "tex.eps"],
  [/^LaTeX Error: Unknown graphics extension: \.e?ps\b/i, "tex.eps"],
  [/^LaTeX Error: File [`'](.+?\.(?:sty|cls))' not found/, "tex.packageMissing"],
  [/^LaTeX Error: File [`'](.+?)' not found/, "tex.fileMissing"],
  [/^Undefined control sequence/, "tex.undefinedCommand"],
  [/^Missing \$ inserted/, "tex.missingDollar"],
  [/^(?:Extra \}|Too many \}'s)/, "tex.extraBrace"],
  [/^Missing [{}] inserted/, "tex.missingBrace"],
  [/^(?:Runaway argument|File ended while scanning|Paragraph ended before)/, "tex.unclosedBrace"],
  [/^LaTeX Error: \\begin\{(.+?)\} on input line \d+ ended by/, "tex.notClosed"],
  [/^LaTeX Error: Environment (.+?) undefined/, "tex.unknownEnvironment"],
  [/^LaTeX Error: Something's wrong--perhaps a missing \\item/, "tex.missingItem"],
  [/^(?:Extra alignment tab|Misplaced alignment tab)/, "tex.ampersand"],
  [/^(?:Missing number|Illegal unit of measure)/, "tex.badNumber"],
  [/^Double (?:super|sub)script/, "tex.doubleScript"],
  [/^LaTeX Error: Unicode character (\S+)/, "tex.badCharacter"],
  [/^LaTeX Error: Missing \\begin\{document\}/, "tex.missingBegin"],
  [/fontspec.*(?:requires|XeTeX)|cannot-use-pdftex/i, "tex.needsUnicode"],
];

/** Said after the real error, about its consequences. */
const ECHO = /^(?:Emergency stop|\s*==> Fatal error|Interruption|That makes 100 errors)/;
const NOTICE = /^(?:LaTeX|Package natbib|Package biblatex) Warning: (Citation|Reference) [`'](.+?)'.* on input line (\d+)/;
const LOCATED = /^(?!l\.)((?:[A-Za-z]:)?[^:]+):(\d+): (.*)$/;
const LIMIT = 10;
/** Where LaTeX breaks the long lines of its log, when it does not accept another width. */
const LOG_WIDTH = 79;

function unwrap(log: string): string[] {
  const lines: string[] = [];
  let open = false;
  for (const line of log.split(/\r?\n/)) {
    if (open) lines[lines.length - 1] += line;
    else lines.push(line);
    open = line.length === LOG_WIDTH;
  }
  return lines;
}

export function findProblems(log: string): Problem[] {
  const lines = unwrap(log);
  const problems: Problem[] = [];
  const seen = new Set<string>();
  const add = (problem: Problem, id: string) => {
    if (seen.has(id) || problems.length >= LIMIT) return;
    seen.add(id);
    problems.push(problem);
  };

  // For a missing package LaTeX gives the reason and the place on two different lines.
  const bare = lines.findIndex((l) => l.startsWith("! LaTeX Error: "));
  const stop = lines.find((l) => LOCATED.test(l) && ECHO.test(LOCATED.exec(l)![3]));
  const located = lines.some((l) => LOCATED.test(l) && !ECHO.test(LOCATED.exec(l)![3]));
  if (!located && bare >= 0 && stop) {
    const [, file, line] = LOCATED.exec(stop)!;
    lines[bare] = `${file}:${line}: ${lines[bare]}`;
  }

  const texLive = lines.some((l) => l.startsWith("This is ") && l.includes("(TeX Live "));
  lines.forEach((text, index) => {
    const found = LOCATED.exec(text);
    if (!found) return;
    const line = Number(found[2]);
    // LaTeX errors repeat the exclamation mark of the log.
    const original = found[3].replace(/^!\s*/, "").trim();
    if (ECHO.test(original)) return;
    let [match, key] = explainRule(original);
    let name = match?.[1] ?? "";
    let at = line;
    if (key === "tex.undefinedCommand") {
      // The log cuts the source line right after the command it does not know.
      const source = lines.slice(index).find((l) => l.startsWith(`l.${line} `)) ?? "";
      name = /(\\(?:[A-Za-z@]+|.))\s*$/.exec(source)?.[1] ?? "";
      if (!name) key = "tex.other";
    }
    // Only MiKTeX fetches packages by itself.
    if (key === "tex.packageMissing" && texLive) key = "tex.packageMissingMac";
    if (key === "tex.notClosed") at = Number(/on input line (\d+)/.exec(original)?.[1]);
    let file = found[1].replace(/\\/g, "/").replace(/^\.\//, "");
    // Errors on one line are nearly always the same mistake.
    add({ key, name, file, line: at, original, notice: false }, `${file}:${line}`);
  });

  const stopped = problems.length > 0;
  // Said by Postilla itself, without a file and a line.
  const eps = lines.find((l) => l.includes("Postilla: EPS/PS figures are not converted"));
  if (eps && !problems.some(({ key }) => key === "tex.eps")) {
    add({ key: "tex.eps", name: "", file: "", line: 0, original: eps.replace(/^!\s*/, ""), notice: false }, "eps");
  }
  // XeLaTeX needs Ghostscript to draw them, which is off, and the PDF comes out all the same.
  const pstricks =
    lines.some((l) => l.startsWith("This is XeTeX")) &&
    lines.find((l) => /^Package: pstricks |[\/\\]pstricks\.(?:sty|tex)\b/.test(l));
  if (pstricks) {
    add({ key: "tex.pstricks", name: "", file: "", line: 0, original: pstricks, notice: true }, "pstricks");
  }
  // An error stops the work before the bibliography, so every citation would look missing.
  if (stopped) return problems;
  for (const text of lines) {
    const missing = /^I couldn't open (?:database|style) file (.+)$|^ERROR - Cannot find '(.+)'!/.exec(text);
    if (missing) {
      const name = missing[1] ?? missing[2];
      add({ key: "tex.fileMissing", name, file: "", line: 0, original: text, notice: true }, name);
    }
    const notice = NOTICE.exec(text);
    if (notice) {
      const [, kind, name, line] = notice;
      const key = kind === "Citation" ? "tex.citation" : "tex.reference";
      add({ key, name, file: "", line: Number(line), original: text, notice: true }, `${kind} ${name}`);
    }
  }
  return problems;
}

function explainRule(original: string): [RegExpExecArray | null, Key] {
  for (const [pattern, key] of RULES) {
    const match = pattern.exec(original);
    if (match) return [match, key];
  }
  return [null, "tex.other"];
}
