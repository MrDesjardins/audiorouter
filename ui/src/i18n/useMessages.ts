import { useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
// Initialize the shared instance even when a component is rendered alone
// (tests, storybook-like harnesses) rather than through main.tsx.
import { i18n } from "./index";
import type { MessageKey } from "./generated/messageKeys";

export type MessageOptions = Record<string, unknown>;

/**
 * Translation function for components. It re-renders on a language change and
 * only accepts keys generated from en.json.
 */
function subscribeToLanguage(notify: () => void) {
  i18n.on("languageChanged", notify);
  return () => i18n.off("languageChanged", notify);
}
const currentLanguage = () => i18n.language;

/**
 * Re-render on a language change and nothing else. Components redrawn 20 times
 * a second (meters, live connections) use this with `tx`/`liveLabels` instead
 * of `useMessages`: react-i18next's hook builds a translator on every render,
 * which #260 measured at ~30 MiB per 6 s on a 90-node route.
 */
export function useLanguage(): string {
  return useSyncExternalStore(subscribeToLanguage, currentLanguage, currentLanguage);
}

export function useMessages(): (key: MessageKey, options?: MessageOptions) => string {
  const { t } = useTranslation();
  return (key, options) => (t as unknown as (key: string, options?: MessageOptions) => string)(key, options);
}
