import { useCallback, useEffect, useRef, useState } from "react";
import type { ApplicationInfo } from "@audiorouter/contracts";
import { EDITOR_HIDDEN_EVENT, isEditorHidden, startVisiblePolling } from "./editorVisibility";

/** While the Apps tab is open; elsewhere only focus and explicit refreshes. */
export const APP_USAGE_POLL_MS = 10_000;
/** The second read of each refresh, after the backend rebuilt its list. */
export const APP_USAGE_FOLLOW_UP_MS = 600;

export interface ApplicationUsageState {
  applications: ApplicationInfo[];
  /** False until the first answer; the UI shows a placeholder until then. */
  loaded: boolean;
  /** The last refresh failed; `applications` still holds the last good list. */
  stale: boolean;
}

/** A stable fingerprint of what the checks read, to skip no-op renders. */
export function usageFingerprint(applications: readonly ApplicationInfo[]): string {
  return applications
    .map(
      (application) =>
        `${application.processId}:${application.executable}:${(application.audioEndpoints ?? [])
          .map((endpoint) => `${endpoint.deviceId}/${endpoint.direction}/${endpoint.active ? 1 : 0}`)
          .join(",")}`,
    )
    .sort()
    .join("|");
}

/**
 * Which apps use which devices, refreshed when it matters:
 * - when the window regains focus (the user comes back from changing
 *   Discord's settings and sees the result at once);
 * - every 10 s, only while `polling` (the Apps tab is open) and the window
 *   is visible;
 * - on `refresh()`.
 *
 * The backend answers `apps.list` at once with the list its inventory thread
 * built last, and asks that thread for a newer one when it has aged. Each
 * refresh therefore reads twice: now, and `APP_USAGE_FOLLOW_UP_MS` later to
 * pick up the newer list (a changed Discord setting shows within about
 * half a second). It is never polled fast and never while the window is
 * hidden.
 */
export function useApplicationUsage(
  listApplications: (() => Promise<ApplicationInfo[]>) | null,
  { polling }: { polling: boolean },
): ApplicationUsageState & { refresh: () => void } {
  const [state, setState] = useState<ApplicationUsageState>({ applications: [], loaded: false, stale: false });
  const fingerprint = useRef<string | null>(null);
  const generation = useRef(0);
  const inFlight = useRef(false);
  const pending = useRef(false);
  const followUp = useRef<number | undefined>(undefined);

  const read = useCallback(() => {
    if (!listApplications || isEditorHidden()) return;
    if (inFlight.current) {
      pending.current = true;
      return;
    }
    inFlight.current = true;
    const current = ++generation.current;
    listApplications()
      .then((applications) => {
        if (current !== generation.current || isEditorHidden()) return;
        const next = usageFingerprint(applications);
        if (next === fingerprint.current) {
          setState((previous) =>
            previous.stale || !previous.loaded ? { ...previous, loaded: true, stale: false } : previous,
          );
          return;
        }
        fingerprint.current = next;
        setState({ applications, loaded: true, stale: false });
      })
      .catch(() => {
        if (current !== generation.current || isEditorHidden()) return;
        // Keep the last good list (UI-17); mark it so the UI can say so.
        setState((previous) => (previous.stale ? previous : { ...previous, loaded: true, stale: true }));
      })
      .finally(() => {
        if (current === generation.current) {
          inFlight.current = false;
          if (pending.current) {
            pending.current = false;
            read();
          }
        }
      });
  }, [listApplications]);

  const refresh = useCallback(() => {
    read();
    window.clearTimeout(followUp.current);
    followUp.current = window.setTimeout(() => {
      followUp.current = undefined;
      if (!isEditorHidden()) read();
    }, APP_USAGE_FOLLOW_UP_MS);
  }, [read]);

  useEffect(() => () => window.clearTimeout(followUp.current), []);

  useEffect(() => {
    // A new backend: forget the old answer and anything still in flight.
    generation.current += 1;
    inFlight.current = false;
    pending.current = false;
    fingerprint.current = null;
    if (!isEditorHidden()) refresh();
    const onFocus = () => {
      if (!isEditorHidden()) refresh();
    };
    const onVisible = () => {
      if (!isEditorHidden()) refresh();
    };
    const onNativeVisibility = () => {
      if (!isEditorHidden()) refresh();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener(EDITOR_HIDDEN_EVENT, onNativeVisibility);
    return () => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener(EDITOR_HIDDEN_EVENT, onNativeVisibility);
      generation.current += 1;
      pending.current = false;
    };
  }, [refresh]);

  useEffect(() => {
    if (!polling) return;
    return startVisiblePolling(APP_USAGE_POLL_MS, refresh, { immediate: false, refreshOnRestore: false });
  }, [polling, refresh]);

  return { ...state, refresh };
}
