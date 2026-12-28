export const EDITOR_HIDDEN_EVENT = "audiorouter:editor-hidden";

let nativeHidden: boolean | undefined;
let lastGlobalNativeHidden = false;
let subscriptions = 0;

function readGlobalNativeHidden(): boolean {
  return typeof window !== "undefined" && window.__audiorouterEditorHidden === true;
}

function readNativeHidden(): boolean {
  const global = readGlobalNativeHidden();
  if (nativeHidden === undefined || global !== lastGlobalNativeHidden) {
    nativeHidden = global;
    lastGlobalNativeHidden = global;
  }
  return nativeHidden;
}

export function isEditorHidden(): boolean {
  if (typeof window === "undefined" || typeof document === "undefined") return false;
  if (readNativeHidden()) return true;
  return document.hidden === true || document.visibilityState === "hidden";
}

export function subscribeEditorVisibility(listener: (hidden: boolean) => void): () => void {
  if (typeof window === "undefined" || typeof document === "undefined") return () => {};
  if (subscriptions === 0) {
    nativeHidden = undefined;
    lastGlobalNativeHidden = false;
  }
  subscriptions += 1;
  let previous = isEditorHidden();
  const notify = () => {
    const hidden = isEditorHidden();
    if (hidden === previous) return;
    previous = hidden;
    listener(hidden);
  };
  const onDocumentVisibility = () => notify();
  const onNativeVisibility = (event: Event) => {
    const detail = (event as CustomEvent<unknown>).detail;
    if (typeof detail === "boolean") {
      nativeHidden = detail;
      lastGlobalNativeHidden = readGlobalNativeHidden();
    } else {
      nativeHidden = undefined;
      lastGlobalNativeHidden = false;
      readNativeHidden();
    }
    notify();
  };
  document.addEventListener("visibilitychange", onDocumentVisibility);
  window.addEventListener(EDITOR_HIDDEN_EVENT, onNativeVisibility);
  return () => {
    document.removeEventListener("visibilitychange", onDocumentVisibility);
    window.removeEventListener(EDITOR_HIDDEN_EVENT, onNativeVisibility);
    subscriptions -= 1;
    if (subscriptions === 0) {
      nativeHidden = undefined;
      lastGlobalNativeHidden = false;
    }
  };
}

export function startVisiblePolling(
  intervalMs: number,
  poll: () => void,
  { immediate = true, refreshOnRestore = true }: { immediate?: boolean; refreshOnRestore?: boolean } = {},
): () => void {
  if (typeof window === "undefined") return () => {};
  let stopped = false;
  let timer: number | null = null;
  const stopTimer = () => {
    if (timer === null) return;
    window.clearInterval(timer);
    timer = null;
  };
  const startTimer = () => {
    if (stopped || timer !== null) return;
    timer = window.setInterval(() => {
      if (!isEditorHidden()) poll();
    }, intervalMs);
  };
  const unsubscribe = subscribeEditorVisibility((hidden) => {
    if (stopped) return;
    if (hidden) {
      stopTimer();
      return;
    }
    if (refreshOnRestore) poll();
    startTimer();
  });
  if (!isEditorHidden()) {
    if (immediate) poll();
    startTimer();
  }
  return () => {
    stopped = true;
    unsubscribe();
    stopTimer();
  };
}
