import { expect, test } from "vitest";
import { byline } from "./versions";

test("shows a bad date as it is", () => {
  expect(byline({ id: "1", author: "Anna", mine: false, date: "boh", message: "" })).toBe("Anna, boh");
});
