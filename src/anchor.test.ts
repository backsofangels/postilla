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

test("finds nothing when the words are in too many places to compare", () => {
  const anchor = { before: "prima ", quote: "uno", after: " dopo" };
  expect(locate("uno ".repeat(1000), anchor)).toMatchObject({ found: true });
  expect(locate("uno ".repeat(1001), anchor)).toBeUndefined();
  expect(locate(`${"uno ".repeat(1001)}prima uno dopo`, anchor)).toMatchObject({ found: true });
});

test.each([
  ["a", "a"],
  ["a".repeat(1_000_000), "b" + "a".repeat(5000)],
  ["a".repeat(1_000_000), "a".repeat(5000)],
  ["a", "ab" + "a".repeat(5000)],
  ["a", "a".repeat(5000) + "b"],
])("gives up on crafted comments quickly (%#)", (piece, quote) => {
  const long = piece.repeat(Math.ceil(1_000_000 / piece.length));
  const start = performance.now();
  for (let i = 0; i < 20; i++) locate(long, { before: "x".repeat(1000), quote, after: "y".repeat(1000) });
  expect(performance.now() - start).toBeLessThan(3000);
  // The same around the words, under the one budget of all the comments of a file.
  const context = { before: "ab" + "a".repeat(58), quote, after: "ab" + "a".repeat(58) };
  const shared = performance.now();
  for (let i = 0; i < 200; i++) locate(long, context, shared + 1000);
  expect(performance.now() - shared).toBeLessThan(3000);
});

test("tells apart long quotes with the same start", () => {
  const start = "x".repeat(100);
  const both = `${start} uno. ${start} due.`;
  expect(locate(both, { before: "", quote: `${start} due`, after: "" })).toMatchObject({ from: both.lastIndexOf(start) });
});
