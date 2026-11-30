/** @vitest-environment jsdom */
import { afterEach, describe, expect, it, vi } from "vitest";
import { DONATION_URL, openDonationPage } from "./donation";

type ShellWindow = { __TAURI_INTERNALS__?: { invoke?: (command: string) => Promise<unknown> } };

afterEach(() => {
  delete (window as ShellWindow).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

describe("openDonationPage", () => {
  it("asks the desktop shell to open its fixed donation page", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    (window as ShellWindow).__TAURI_INTERNALS__ = { invoke };
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    const failure = vi.fn();
    openDonationPage(failure);
    await Promise.resolve();
    expect(invoke).toHaveBeenCalledWith("open_donation_page");
    expect(open).not.toHaveBeenCalled();
    expect(failure).not.toHaveBeenCalled();
  });

  it("tells the user when the shell cannot open the browser", async () => {
    (window as ShellWindow).__TAURI_INTERNALS__ = { invoke: vi.fn().mockRejectedValue(new Error("no browser")) };
    const failure = vi.fn();
    openDonationPage(failure);
    await vi.waitFor(() => expect(failure).toHaveBeenCalledOnce());
  });

  it("opens GitHub Sponsors in a new tab without the shell", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    openDonationPage(vi.fn());
    expect(DONATION_URL).toBe("https://github.com/sponsors/MrDesjardins");
    expect(open).toHaveBeenCalledWith(DONATION_URL, "_blank", "noopener,noreferrer");
  });
});
