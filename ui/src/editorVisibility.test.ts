/** @vitest-environment jsdom */
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  EDITOR_HIDDEN_EVENT,
  isEditorHidden,
  startVisiblePolling,
  subscribeEditorVisibility,
} from "./editorVisibility";

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  delete window.__audiorouterEditorHidden;
});

describe("editor visibility", () => {
  it("honors document visibility, the native event detail and the initial window state", () => {
    expect(isEditorHidden()).toBe(false);
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    expect(isEditorHidden()).toBe(true);
    vi.restoreAllMocks();
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    expect(isEditorHidden()).toBe(true);
    vi.restoreAllMocks();
    window.__audiorouterEditorHidden = true;
    expect(isEditorHidden()).toBe(true);
    window.__audiorouterEditorHidden = false;
    expect(isEditorHidden()).toBe(false);
  });

  it("uses the native event detail while the document stays visible and ignores blur", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeEditorVisibility(listener);
    window.dispatchEvent(new Event("blur"));
    expect(isEditorHidden()).toBe(false);
    expect(listener).not.toHaveBeenCalled();

    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    expect(document.visibilityState).not.toBe("hidden");
    expect(isEditorHidden()).toBe(true);
    expect(listener).toHaveBeenCalledWith(true);

    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    expect(listener).toHaveBeenCalledTimes(1);

    window.__audiorouterEditorHidden = false;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: false }));
    expect(isEditorHidden()).toBe(false);
    expect(listener).toHaveBeenLastCalledWith(false);

    unsubscribe();
    window.__audiorouterEditorHidden = true;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it("polls only while visible, refreshes immediately on restore and stops on cleanup", () => {
    vi.useFakeTimers();
    const poll = vi.fn();
    const stop = startVisiblePolling(100, poll);
    expect(poll).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(2);

    window.dispatchEvent(new Event("blur"));
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(3);

    window.__audiorouterEditorHidden = true;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    vi.advanceTimersByTime(1_000);
    expect(poll).toHaveBeenCalledTimes(3);

    window.__audiorouterEditorHidden = false;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: false }));
    expect(poll).toHaveBeenCalledTimes(4);
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(5);

    stop();
    vi.advanceTimersByTime(500);
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: false }));
    expect(poll).toHaveBeenCalledTimes(5);
  });

  it("starts suspended when the window state says the editor is already hidden", () => {
    vi.useFakeTimers();
    window.__audiorouterEditorHidden = true;
    const poll = vi.fn();
    const stop = startVisiblePolling(100, poll);
    vi.advanceTimersByTime(500);
    expect(poll).not.toHaveBeenCalled();

    window.__audiorouterEditorHidden = false;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: false }));
    expect(poll).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(2);
    stop();
  });

  it("can restart its interval on restore without a second refresh", () => {
    vi.useFakeTimers();
    const poll = vi.fn();
    const stop = startVisiblePolling(100, poll, { immediate: false, refreshOnRestore: false });
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(1);

    window.__audiorouterEditorHidden = true;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: true }));
    vi.advanceTimersByTime(300);
    expect(poll).toHaveBeenCalledTimes(1);

    window.__audiorouterEditorHidden = false;
    window.dispatchEvent(new CustomEvent(EDITOR_HIDDEN_EVENT, { detail: false }));
    expect(poll).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(100);
    expect(poll).toHaveBeenCalledTimes(2);
    stop();
  });
});
