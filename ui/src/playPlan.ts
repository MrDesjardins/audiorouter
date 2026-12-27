import type { Session } from "@audiorouter/contracts";
import { sameSessionDraft } from "./sessionInventory";

/**
 * What the Play button sends to the backend. The UI decides nothing about the
 * route's shape: the backend picks the worker (one rule shared with REST and
 * MCP, `crates/control/src/worker_choice.rs`) and refuses what it cannot play.
 * The only thing the UI chooses is whether the route on screen is the saved
 * one or an unsaved edit that is sent as a preview candidate.
 */
export interface PlayPlan {
  /** The unsaved edit to preview, or undefined when the screen shows the saved route. */
  candidate?: Session;
}

export function playPlan(draft: Session, saved: Session): PlayPlan {
  return sameSessionDraft(draft, saved) ? {} : { candidate: draft };
}
