import { i18n } from "./i18n";

/**
 * Case-fold text for interface searches. JavaScript's locale-insensitive
 * lowercase leaves Turkish İ as "i" plus a combining dot and keeps dotless ı,
 * so search misses text typed with the other I case. Fold every I form to "i"
 * so matching does not depend on the system locale or the document language.
 */
export function searchFold(value: string): string {
  return value
    .toLowerCase()
    .replace(/i\u0307/g, "i")
    .replace(/ı/g, "i");
}

/** Lowercase display text with the active interface language's casing rules. */
export function languageLowerCase(value: string, language: string = i18n.language): string {
  return language === "tr" ? value.toLocaleLowerCase("tr") : value.toLowerCase();
}
