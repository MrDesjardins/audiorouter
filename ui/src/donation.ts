/** Where donations go: GitHub Sponsors, the channel named in `.github/FUNDING.yml`. */
export const DONATION_URL = "https://github.com/sponsors/MrDesjardins";

/**
 * Open the donation page: through the desktop shell's fixed-URL command, or a
 * new browser tab when there is no shell. `onFailure` runs when the shell
 * cannot open the browser, so the user still learns where to donate.
 */
export function openDonationPage(onFailure: () => void) {
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  if (!invoke) {
    window.open(DONATION_URL, "_blank", "noopener,noreferrer");
    return;
  }
  void invoke("open_donation_page").catch(onFailure);
}
