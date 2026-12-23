import {
  closeSearchPanel,
  findNext,
  findPrevious,
  getSearchQuery,
  openSearchPanel,
  replaceAll,
  replaceNext,
  search,
  SearchQuery,
  searchKeymap,
  setSearchQuery,
} from "@codemirror/search";
import { type EditorView, keymap, type Panel, runScopeHandlers, type ViewUpdate } from "@codemirror/view";
import { t } from "./i18n";
import { element } from "./window";

/**
 * The panel that comes with CodeMirror reads \n and \r as special characters,
 * so it cannot find \newcommand or \ref. This one always takes words as they are.
 */
function createPanel(view: EditorView): Panel {
  const field = (label: string) => {
    const input = document.createElement("input");
    input.placeholder = label;
    input.ariaLabel = label;
    input.oninput = commit;
    return input;
  };
  const button = (label: string, run: (view: EditorView) => boolean) => {
    const created = element("button", label);
    created.type = "button";
    created.onclick = () => run(view);
    return created;
  };
  const find = field(t("find.find"));
  find.setAttribute("main-field", "true");
  const replace = field(t("find.replaceWith"));
  replace.name = "replace";
  const matchCase = document.createElement("input");
  matchCase.type = "checkbox";
  matchCase.onchange = commit;
  const label = element("label");
  label.append(matchCase, t("find.matchCase"));
  const count = element("span", "", "count");
  count.role = "status";

  function commit() {
    const query = new SearchQuery({
      search: find.value,
      replace: replace.value,
      caseSensitive: matchCase.checked,
      literal: true,
    });
    if (!query.eq(getSearchQuery(view.state))) view.dispatch({ effects: setSearchQuery.of(query) });
  }

  function show() {
    const query = getSearchQuery(view.state);
    if (find.value !== query.search) find.value = query.search;
    if (replace.value !== query.replace) replace.value = query.replace;
    matchCase.checked = query.caseSensitive;
    count.textContent = query.valid ? countMatches(view, query) : "";
  }

  const first = element("div");
  first.append(find, button(t("find.previous"), findPrevious), button(t("find.next"), findNext), count, label);
  const second = element("div");
  second.append(
    replace,
    button(t("find.replace"), replaceNext),
    button(t("find.replaceAll"), replaceAll),
    button(t("panel.close"), closeSearchPanel),
  );
  const dom = element("div", "", "find");
  dom.role = "search";
  dom.append(first, second);
  dom.onkeydown = (event) => {
    if (runScopeHandlers(view, event, "search-panel")) event.preventDefault();
    else if (event.key === "Enter" && event.target instanceof HTMLInputElement) {
      event.preventDefault();
      if (event.target === replace) replaceNext(view);
      else if (event.shiftKey) findPrevious(view);
      else findNext(view);
    }
  };
  show();
  return {
    dom,
    top: true,
    mount: () => find.select(),
    update(update: ViewUpdate) {
      const asked = update.transactions.some((tr) => tr.effects.some((effect) => effect.is(setSearchQuery)));
      if (asked || update.docChanged || update.selectionSet) show();
    },
  };
}

const MAX_COUNT = 1000;

function countMatches(view: EditorView, query: SearchQuery) {
  const { from, to } = view.state.selection.main;
  const cursor = query.getCursor(view.state);
  let total = 0;
  let current = 0;
  for (let next = cursor.next(); !next.done; next = cursor.next()) {
    total++;
    if (next.value.from === from && next.value.to === to) current = total;
    if (total >= MAX_COUNT) return t("find.many", { n: String(MAX_COUNT) });
  }
  if (!total) return t("find.none");
  return current ? t("find.position", { i: String(current), n: String(total) }) : t("find.total", { n: String(total) });
}

/** The command for "go to line" is left out: it has a panel of its own, in English. */
const keys = searchKeymap.filter((binding) => binding.key !== "Mod-Alt-g");

function openReplace(view: EditorView) {
  openSearchPanel(view);
  view.dom.querySelector<HTMLInputElement>(".find input[name=replace]")?.select();
  return true;
}

export const find = [
  search({ literal: true, top: true, createPanel }),
  keymap.of([...keys, { key: "Mod-h", run: openReplace, scope: "editor search-panel" }]),
];

export const findPhrases = {
  "current match": t("find.current"),
  "on line": t("find.onLine"),
  "replaced match on line $": t("find.replacedOne"),
  "replaced $ matches": t("find.replacedMany"),
  Completions: t("complete.title"),
};

export { openSearchPanel };
