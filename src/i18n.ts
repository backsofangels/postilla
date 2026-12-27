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
  // The webview of macOS is the only one that says "Macintosh", and only there MacTeX counts.
  const mac = error === "no_engine" && navigator.userAgent.includes("Macintosh");
  const key = mac ? "error.no_engine_mac" : `error.${error}`;
  return key in strings ? t(key as Key) : t("error.io");
}
