import { expect, test } from "vitest";
import { createState, lineEndings } from "./editor";

const roundTrip = (text: string, typed = "") => {
  const state = createState("main.tex", text, () => {});
  const next = state.update({ changes: { from: 0, insert: state.toText(typed) } }).state;
  return next.doc.sliceString(0, undefined, lineEndings(text).join);
};

test.each(["", "a", "a\nb\n", "a\r\nb\r\n", "a\r\nb\nc\r\n", "a\rb", "a\r\r\nb", "\uFEFFperché\r\n"])(
  "gives back exactly %j",
  (text) => {
    expect(roundTrip(text)).toBe(text);
    expect(roundTrip(text, "x")).toBe("x" + text);
  },
);

test("pasted lines take the endings of the file", () => {
  expect(roundTrip("a\r\nb", "1\n2\n")).toBe("1\r\n2\r\na\r\nb");
  expect(roundTrip("a\nb", "1\r\n2\r\n")).toBe("1\n2\na\nb");
});
