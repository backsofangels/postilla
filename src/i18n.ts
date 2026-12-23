import en from "./i18n/en.json";
import it from "./i18n/it.json";

export type Key = keyof typeof it;

export const language = navigator.language.startsWith("it") ? "it" : "en";
const strings: Record<Key, string> = language === "it" ? it : en;

export function t(key: Key, values: Record<string, string> = {}): string {
  return strings[key].replace(/\{(\w+)\}/g, (whole, name) => values[name] ?? whole);
}

/** Turns an error code from Rust into a sentence. */
export function explain(error: unknown): string {
  const key = `error.${error}`;
  return key in strings ? t(key as Key) : t("error.io");
}
