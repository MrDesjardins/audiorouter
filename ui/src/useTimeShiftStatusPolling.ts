import { useEffect, useEffectEvent } from "react";
import { startVisiblePolling } from "./editorVisibility";

export const TIME_SHIFT_STATUS_POLL_MS = 1000;

export function useTimeShiftStatusPolling({
  enabled,
  nodeIds,
  pollStatus,
}: {
  enabled: boolean;
  nodeIds: string;
  pollStatus: (nodeId: string) => void;
}) {
  const poll = useEffectEvent((nodeId: string) => pollStatus(nodeId));
  useEffect(() => {
    if (!enabled || nodeIds === "") return;
    const ids = nodeIds.split(",");
    return startVisiblePolling(TIME_SHIFT_STATUS_POLL_MS, () => {
      for (const nodeId of ids) poll(nodeId);
    });
  }, [enabled, nodeIds]);
}
