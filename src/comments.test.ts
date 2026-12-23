import { expect, test } from "vitest";
import { threadsOf } from "./comments";

const place = { file: "main.tex", before: "", quote: "x", after: "" };
const message = (id: string, more: object) => ({ id, text: id, author: "Anna", date: "", missing: false, ...more });

test("groups the answers and follows who closes and opens again", () => {
  const messages = [
    message("b", { thread: "a", resolved: true }),
    message("a", { place }),
    message("lost", { thread: "nobody" }),
  ];
  expect(threadsOf(messages)).toMatchObject([{ first: { id: "a" }, answers: [{ id: "b" }], resolved: true }]);
  expect(threadsOf([...messages, message("c", { thread: "a" })])[0].resolved).toBe(false);
});
