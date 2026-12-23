import { expect, test } from "vitest";
import { anchorAt, locate } from "./anchor";

const text = "Le reti sono comuni. La batteria dura poco. Le reti sono care. La batteria dura poco. Fine.";
const second = text.lastIndexOf("La batteria");
const anchor = anchorAt(text, second, second + "La batteria dura poco.".length);
const at = (changed: string) => {
  const place = locate(changed, anchor);
  return place && { ...place, words: changed.slice(place.from, place.to) };
};

test("finds the same words after other changes, also when they are repeated", () => {
  expect(at(text)).toMatchObject({ from: second, found: true });
  expect(at(`Prima. ${text.replace("Fine", "Poi")}`)).toMatchObject({ from: second + 7, found: true });
});

test("keeps the place when the words change", () => {
  const changed = `${text.slice(0, second)}La pila finisce subito.${text.slice(second + anchor.quote.length)}`;
  expect(at(changed)).toMatchObject({ from: second, found: false });
});

test("says when nothing is left", () => {
  expect(at("Tutto un altro testo.")).toBeUndefined();
  expect(locate("", { before: "", quote: "", after: "" })).toBeUndefined();
});
