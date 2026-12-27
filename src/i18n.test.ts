import { expect, test, vi } from "vitest";
import { explain, t } from "./i18n";
import en from "./i18n/en.json";
import it from "./i18n/it.json";

const placeholders = (strings: Record<string, string>) =>
  Object.entries(strings).map(([key, text]) => [key, text.match(/\{\w+\}/g)]);

test("Italian and English have the same keys and placeholders", () => {
  expect(placeholders(en)).toEqual(placeholders(it));
});

test("the interface never uses Git words", () => {
  const text = Object.values({ ...it }).concat(Object.values(en)).join("\n");
  expect(text).not.toMatch(/\b(commit|push|pull|merge|branch|clon|repositor|remot|token|ssh)/i);
});

test("only on macOS a missing LaTeX names MacTeX too", () => {
  const said = (userAgent: string) => {
    vi.stubGlobal("navigator", { userAgent });
    return explain("no_engine");
  };
  expect(said("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)")).toBe(t("error.no_engine_mac"));
  expect(said("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe(t("error.no_engine"));
  vi.unstubAllGlobals();
});
