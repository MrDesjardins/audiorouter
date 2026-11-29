import { expect, test } from "./browser-test";
import { controlsCovered, clippedSelectText } from "./ui-audits";

const MESSAGE = `
  <div class="workspace-notifications" data-testid="injected-message">
    <div class="global-action-message is-error" role="alert">
      <span class="global-action-message-icon" aria-hidden="true"></span>
      <span class="global-action-message-text">No audio started. Choose an output.</span>
      <div class="global-action-message-actions">
        <span class="copy-error"><button type="button" class="secondary">Copy error</button></span>
        <button type="button" class="secondary">Go to Headphones</button>
      </div>
      <button type="button" class="secondary global-action-message-dismiss" aria-label="Dismiss">x</button>
    </div>
  </div>`;

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`R32-01: a message's Copy error and action buttons never cover each other in ${theme}`, async ({ page }) => {
    await page.addInitScript((theme) => localStorage.setItem("audiorouter.ui.theme", theme), theme);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
    await page.evaluate((html) => document.body.insertAdjacentHTML("beforeend", html), MESSAGE);
    const result = await controlsCovered(page, "message", '[data-testid="injected-message"]');
    expect(result.judged).toBeGreaterThanOrEqual(3);
    expect(result.found).toEqual([]);
  });
}

test("R32-02: the hit-test audit catches a control covered by an injected element", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/route-harness.html");
  await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
  await page.evaluate((html) => document.body.insertAdjacentHTML("beforeend", html), MESSAGE);
  // Cover the Copy error button's centre with a higher element.
  await page.evaluate(() => {
    const copy = document.querySelector('[data-testid="injected-message"] .copy-error button');
    const box = copy!.getBoundingClientRect();
    const cover = document.createElement("div");
    cover.style.cssText = `position:fixed;left:${box.left}px;top:${box.top}px;width:${box.width}px;height:${box.height}px;z-index:99;background:transparent`;
    cover.setAttribute("data-testid", "cover");
    document.body.append(cover);
  });
  const result = await controlsCovered(page, "message", '[data-testid="injected-message"]');
  expect(result.found.some((entry) => entry.includes("covered"))).toBe(true);
});

const RECORDER_FIELDSET = (format: string) => `
  <section class="workbench-page" data-testid="injected-recording" style="width:420px">
    <section class="panel recorder-actions">
      <fieldset>
        <legend>Setup</legend>
        <label>Format
          <select aria-label="Recorder format"><option>${format}</option></select>
        </label>
        <label>Channels
          <select aria-label="Channels"><option>Stereo</option></select>
        </label>
      </fieldset>
    </section>
  </section>`;

for (const { language, format } of [
  { language: "en", format: "WAV 24-bit (best for editing)" },
  { language: "fr", format: "WAV 24 bits (idéal pour le montage)" },
]) {
  test(`R32-06: the Recording format select shows its whole label in ${language}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
    await page.evaluate((html) => document.body.insertAdjacentHTML("beforeend", html), RECORDER_FIELDSET(format));
    const found = await clippedSelectText(page, `recording-${language}`, '[data-testid="injected-recording"]');
    expect(found).toEqual([]);
  });
}
