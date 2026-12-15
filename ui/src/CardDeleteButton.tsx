import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons";
import { useMessages } from "./i18n/useMessages";

/** How long the first click waits for the second one. */
const ARMED_MS = 3000;
/** A double-click is one gesture, not a confirmation. */
const CONFIRM_AFTER_MS = 500;

/**
 * The × on a tool card. It sits where people select and drag the card, so one
 * click only asks; a second, separate click deletes. Waiting, Escape or moving
 * focus away cancels. The question is drawn over the title row and is part of
 * the button, so a click anywhere on it confirms and nothing on the card moves.
 */
export function CardDeleteButton({ name, onDelete }: { name: string; onDelete: () => void }) {
  const tr = useMessages();
  const [armed, setArmed] = useState(false);
  const armedAt = useRef(0);
  useEffect(() => {
    if (!armed) return;
    const timer = setTimeout(() => setArmed(false), ARMED_MS);
    return () => clearTimeout(timer);
  }, [armed]);
  const label = tr(armed ? "g4Canvas.deleteNodeConfirm" : "g4Canvas.deleteNode", { name });
  return (
    <button
      type="button"
      className={`flow-node-delete${armed ? " is-armed" : ""}`}
      aria-label={label}
      title={label}
      onBlur={() => setArmed(false)}
      onPointerLeave={() => setArmed(false)}
      onKeyDown={(event) => {
        if (!armed || event.key !== "Escape") return;
        event.stopPropagation();
        setArmed(false);
      }}
      onClick={(event) => {
        event.stopPropagation();
        if (!armed) {
          armedAt.current = Date.now();
          setArmed(true);
        } else if (Date.now() - armedAt.current >= CONFIRM_AFTER_MS) {
          setArmed(false);
          onDelete();
        }
      }}
    >
      <Icon name="x" />
      {armed && (
        <span className="flow-node-delete-confirm" aria-hidden="true">
          <Icon name="trash-2" size={15} />
          <span>{tr("g4Canvas.deleteNodeConfirmHint")}</span>
          <span className="flow-node-delete-time" style={{ animationDuration: `${ARMED_MS}ms` }} />
        </span>
      )}
    </button>
  );
}
