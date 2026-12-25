import { t } from "./i18n";
import { $, element, visible } from "./window";

export interface Conflict {
  path: string;
  who: string;
  /** The sentences changed by both. None when only the whole file can be chosen. */
  choices: { section: string; before: string; mine: string; theirs: string; after: string }[];
  /** Whether the file still exists on each side. */
  mine: boolean;
  theirs: boolean;
}

export type Pick = "mine" | "theirs" | "both";

export interface Picks {
  path: string;
  picks: Pick[];
}

/** Shows every text changed by both sides. Nothing if the user prefers to decide later. */
export function chooseTexts(conflicts: Conflict[]): Promise<Picks[] | undefined> {
  const dialog = $<HTMLDialogElement>("conflicts");
  const picked: (Pick | undefined)[][] = conflicts.map(({ choices }) => Array(choices.length || 1).fill(undefined));

  const update = () => {
    const all = picked.flat();
    const done = all.filter(Boolean).length;
    $("conflicts-count").textContent = t("conflicts.count", { n: String(done), total: String(all.length) });
    $<HTMLButtonElement>("conflicts-confirm").disabled = done < all.length;
  };
  $("conflicts-list").replaceChildren(
    ...conflicts.map((conflict, file) => {
      const section = element("section");
      section.append(element("h2", visible(conflict.path)));
      for (let index = 0; index < picked[file].length; index++) {
        const pick = (value: Pick) => {
          picked[file][index] = value;
          update();
        };
        const name = `choice-${file}-${index}`;
        section.append(conflict.choices.length ? sentence(conflict, index, name, pick) : wholeFile(conflict, name, pick));
      }
      return section;
    }),
  );
  update();

  return new Promise((resolve) => {
    let result: Picks[] | undefined;
    $("conflicts-confirm").onclick = () => {
      result = conflicts.map(({ path }, file) => ({ path, picks: picked[file] as Pick[] }));
      dialog.close();
    };
    dialog.onclose = () => resolve(result);
    dialog.showModal();
    dialog.querySelector("main")!.scrollTop = 0;
  });
}

function sentence(conflict: Conflict, index: number, name: string, pick: (value: Pick) => void) {
  const { section, before, mine, theirs, after } = conflict.choices[index];
  const who = visible(conflict.who) || t("conflicts.someone");
  const group = element("fieldset");
  group.append(element("legend", section ? t("conflicts.sentenceIn", { who, section: visible(section) }) : t("conflicts.sentence", { who })));
  const preview = element("p", "", "text");
  const result = element("mark");
  preview.append(visible(before), result, visible(after));
  const text = { mine, theirs, both: both(mine, theirs) };
  const choose = (value: Pick) => {
    result.textContent = visible(text[value]);
    preview.hidden = false;
    title.hidden = false;
    pick(value);
  };
  const title = element("h3", t("conflicts.preview"));
  const [start, end] = common(mine, theirs);
  const cards = element("div", "", "cards");
  cards.append(
    option(name, t("conflicts.mine"), () => choose("mine"), marked(mine, start, end)),
    option(name, t("conflicts.theirs", { who }), () => choose("theirs"), marked(theirs, start, end)),
  );
  // With one sentence deleted, both is the same as the other one.
  if (mine.trim() && theirs.trim()) cards.append(option(name, t("conflicts.both"), () => choose("both")));
  title.hidden = preview.hidden = true;
  group.append(cards, title, preview);
  return group;
}

function wholeFile({ who: name, mine, theirs }: Conflict, group: string, pick: (value: Pick) => void) {
  const who = visible(name) || t("conflicts.someone");
  const fields = element("fieldset");
  fields.append(element("legend", t(mine && theirs ? "conflicts.file" : "conflicts.deleted", { who })));
  const cards = element("div", "", "cards");
  cards.append(
    option(group, t(mine ? "conflicts.myFile" : "conflicts.myDeletion"), () => pick("mine")),
    option(group, t(theirs ? "conflicts.theirFile" : "conflicts.theirDeletion", { who }), () => pick("theirs")),
  );
  fields.append(cards);
  return fields;
}

function option(name: string, title: string, choose: () => void, text?: HTMLElement) {
  const input = document.createElement("input");
  input.type = "radio";
  input.name = name;
  input.onchange = choose;
  const label = element("label");
  const heading = element("strong");
  heading.append(input, title);
  label.append(heading, ...(text ? [text] : []));
  return label;
}

/** The same as in Rust, which writes the file. */
export function both(mine: string, theirs: string) {
  return mine + (!mine || /\s$/.test(mine) ? "" : " ") + theirs;
}

/** How much of the two texts is the same at the start and at the end, in whole words. */
export function common(a: string, b: string): [number, number] {
  const [first, second] = [a, b].map((text) => text.match(/\s+|[^\s]+/g) ?? []);
  const shorter = Math.min(first.length, second.length);
  let start = 0;
  while (start < shorter && first[start] === second[start]) start++;
  let end = 0;
  while (end < shorter - start && first[first.length - 1 - end] === second[second.length - 1 - end]) end++;
  return [first.slice(0, start).join("").length, first.slice(first.length - end).join("").length];
}

function marked(text: string, start: number, end: number) {
  const shown = element("span", "", "text");
  if (!text.trim()) shown.append(element("em", t("conflicts.deletedSentence")));
  // Cut before writing the codes: the places are those of the text as it is.
  else {
    const cut = [text.slice(0, start), text.slice(start, text.length - end), text.slice(text.length - end)].map(visible);
    shown.append(cut[0], element("mark", cut[1]), cut[2]);
  }
  return shown;
}
