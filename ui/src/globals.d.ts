/// <reference types="vite/client" />

/** AudioRouter version from ui/package.json, injected at build time (vite.config.ts). */
declare const __APP_VERSION__: string;

interface Window {
  /** Set by the native shell while the editor is hidden or minimized. */
  __audiorouterEditorHidden?: boolean;
}
