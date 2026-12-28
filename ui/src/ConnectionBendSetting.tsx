import type { FlowBend } from "./preferences";
import { useMessages } from "./i18n/useMessages";
import type { MessageKey } from "./i18n/generated/messageKeys";

const CHOICES: ReadonlyArray<{ value: FlowBend; label: MessageKey; help: MessageKey }> = [
  { value: "classic", label: "settings.connectionBend.classic", help: "settings.connectionBend.classicHelp" },
  { value: "arc", label: "settings.connectionBend.arc", help: "settings.connectionBend.arcHelp" },
  { value: "elbow", label: "settings.connectionBend.elbow", help: "settings.connectionBend.elbowHelp" },
  { value: "straight", label: "settings.connectionBend.straight", help: "settings.connectionBend.straightHelp" },
];

/** UI Options → Connection bends: presentation-only shape of the drawn lines. */
export function ConnectionBendSetting({ bend, onChange }: { bend: FlowBend; onChange: (bend: FlowBend) => void }) {
  const tr = useMessages();
  const selected = CHOICES.find((choice) => choice.value === bend) ?? CHOICES[0];
  return (
    <section className="panel connection-bend-panel" aria-labelledby="connection-bend-heading">
      <h3 id="connection-bend-heading">{tr("settings.connectionBend.heading")}</h3>
      <label>
        {tr("settings.connectionBend.label")}
        <select value={selected.value} onChange={(event) => onChange(event.target.value as FlowBend)}>
          {CHOICES.map((choice) => (
            <option key={choice.value} value={choice.value}>
              {tr(choice.label)}
            </option>
          ))}
        </select>
      </label>
      <small className="muted connection-bend-help">
        {tr(selected.help)} {tr("settings.connectionBend.closing")}
      </small>
    </section>
  );
}
