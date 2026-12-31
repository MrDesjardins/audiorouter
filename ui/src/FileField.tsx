import { useState, type ChangeEvent, type InputHTMLAttributes } from "react";
import { useMessages } from "./i18n/useMessages";

/**
 * A file input whose button and "no file" words follow the app language. The
 * browser's own words follow the WebView's language instead. The real input
 * stays in place, so clicking, keyboard use and file drop work as before; its
 * native words are hidden and the translated ones are drawn over them.
 * Give it an `aria-label`: the drawn words are not part of its name.
 */
export function FileField({
  onChange,
  ...input
}: Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "multiple"> & { "aria-label": string }) {
  const tr = useMessages();
  const [fileName, setFileName] = useState<string | null>(null);
  return (
    <span className="file-field">
      <input
        {...input}
        type="file"
        onChange={(event: ChangeEvent<HTMLInputElement>) => {
          onChange?.(event);
          // Read after the handler: most clear the value so the same file can be chosen again.
          setFileName(event.target.files?.[0]?.name ?? null);
        }}
      />
      <span className="file-field-face" aria-hidden="true">
        <span className="file-field-button">{tr("common.chooseFile")}</span>
        <span className="file-field-name">{fileName ?? tr("common.noFileChosen")}</span>
      </span>
    </span>
  );
}
