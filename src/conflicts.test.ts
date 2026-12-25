import { visible } from "./window";
import { expect, test } from "vitest";
import { both, common } from "./conflicts";

test("finds what two sentences have in common, in whole words", () => {
  const [mine, theirs] = ["La durata dipende dalla batteria. ", "La durata dipende dal nodo. "];
  expect(common(mine, theirs)).toEqual(["La durata dipende ".length, 1]);
  expect(common("a a", "a a a")).toEqual([3, 0]);
  expect(common("", "Due.")).toEqual([0, 0]);
});

test("keeps both sentences apart", () => {
  expect(both("Uno.", "Due.")).toBe("Uno. Due.");
  expect(both("Uno.\n", "Due.\n")).toBe("Uno.\nDue.\n");
  expect(both("", "Due.")).toBe("Due.");
});

test("writes invisible and direction characters as codes", () => {
  expect(visible("a\u202eb\u200bc\u0007\n\tè")).toBe("a[U+202E]b[U+200B]c[U+0007]\n\tè");
});
