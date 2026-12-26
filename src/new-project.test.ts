import { expect, test } from "vitest";
import { mainDocument } from "./new-project";

const file = (path: string) => ({ name: path, path, folder: false });

test("opens main.tex, else the first text, else nothing", () => {
  expect(mainDocument([file("a.tex"), file("main.tex")])).toBe("main.tex");
  expect(mainDocument([file("refs.bib"), file("tesi.tex")])).toBe("tesi.tex");
  expect(mainDocument([{ name: "x.tex", path: "x.tex", folder: true }, file("refs.bib")])).toBeUndefined();
});
