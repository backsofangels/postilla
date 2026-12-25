import { expect, test } from "vitest";
// @ts-expect-error The app has no Node types, and Vitest empties imported CSS.
import { readFileSync } from "node:fs";

const css: string = readFileSync("src/styles.css", "utf8");
const BLOCK = /:root(\[data-theme="(?:light|dark)"\])? \{[^}]*\}/g;

function tokens(selector: string): Record<string, string> {
  const block = css.match(BLOCK)?.find((b) => b.startsWith(`${selector} {`) && b.includes("--ink"));
  return Object.fromEntries([...(block ?? "").matchAll(/--([\w-]+): (#[0-9a-f]+);/g)].map((m) => [m[1], m[2]]));
}

const light = tokens(":root");
const dark = tokens(':root[data-theme="dark"]');

function luminance(hex: string): number {
  const full = hex.length === 4 ? hex.replace(/[0-9a-f]/g, "$&$&") : hex;
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(full.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high + 0.05) / (low + 0.05);
}

/** Text colour, then the backgrounds it is written on. "white" is the text of filled controls. */
const PAIRS: [string, string[]][] = [
  ["ink", ["ground", "surface", "raised", "hover", "selected", "active-line", "editor-selection", "red-soft", "warn-soft", "green-soft", "green-mark", "mark", "mark-current", "change-soft"]],
  ["muted", ["ground", "surface", "raised", "active-line", "selected", "red-soft", "warn-soft", "green-soft"]],
  ["blue", ["ground", "surface", "raised", "hover", "active-line"]],
  ["green", ["surface", "active-line", "green-soft"]],
  ["red", ["surface", "active-line", "red-soft"]],
  ["ins", ["green-mark"]],
  ["change", ["surface", "change-soft"]],
  ["white", ["primary", "primary-hover", "green-fill"]],
];

test("both themes define the same tokens", () => {
  expect(Object.keys(light).length).toBeGreaterThan(20);
  expect(Object.keys(dark)).toEqual(Object.keys(light));
});

test.each([["light", light], ["dark", dark]])("text is readable in the %s theme", (_, theme) => {
  for (const [text, backgrounds] of PAIRS) {
    for (const background of backgrounds) {
      const ratio = contrast(text === "white" ? "#ffffff" : theme[text], theme[background]);
      expect(ratio, `${text} on ${background}`).toBeGreaterThanOrEqual(4.5);
    }
  }
});

test("colours are written only in the token blocks", () => {
  // White text on filled controls, and the mark on the PDF page, which stays light.
  const found =
    css
      .replace(BLOCK, "")
      .replace(/\.pdf-mark \{[^}]*\}/, "")
      .replace(/(?<![\w-])color: #fff;/g, "")
      .match(/#[0-9a-f]{3,8}\b|\b(rgb|hsl)a?\(/gi) ?? [];
  expect(found).toEqual([]);
});
