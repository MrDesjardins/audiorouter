import { useEffect, useEffectEvent } from "react";
import type { UiBackend } from "./backend";
import { isEditorHidden, startVisiblePolling, subscribeEditorVisibility } from "./editorVisibility";
import { setVirtualCableStatus } from "./virtualCableStatus";

export const VIRTUAL_CABLE_STATUS_POLL_MS = 2000;

export function useVirtualCableStatusPolling(
  backend: Pick<UiBackend, "connected" | "getVirtualCableStatus">,
  recordUiDiagnostic: (message: string) => void,
) {
  const diagnose = useEffectEvent((message: string) => recordUiDiagnostic(message));
  const connected = backend.connected;
  useEffect(() => {
    const getStatus = backend.getVirtualCableStatus?.bind(backend);
    if (!connected || !getStatus) {
      setVirtualCableStatus(null);
      return;
    }
    let active = true;
    let statusFailed = false;
    let reading = false;
    let epoch = 0;
    const unsubscribe = subscribeEditorVisibility((hidden) => {
      if (hidden) epoch++;
    });
    const poll = () => {
      if (!active || reading || isEditorHidden()) return;
      reading = true;
      const current = epoch;
      getStatus()
        .then((status) => {
          if (active && current === epoch && !isEditorHidden()) {
            statusFailed = false;
            setVirtualCableStatus(status);
          }
        })
        .catch(() => {
          if (active && current === epoch && !statusFailed && !isEditorHidden()) {
            statusFailed = true;
            diagnose("Virtual cable status read failed");
          }
        })
        .finally(() => {
          reading = false;
          // A restore during a slow request owes one fresh read, not a backlog.
          if (current !== epoch) poll();
        });
    };
    const stop = startVisiblePolling(VIRTUAL_CABLE_STATUS_POLL_MS, poll);
    return () => {
      active = false;
      unsubscribe();
      stop();
    };
  }, [backend, connected]);
}
