import type { Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { lowContrastText } from "./ui-audits";
import { test, expect } from "./browser-test";

// UI-18 in-app update, with the desktop shell's update commands answered by
// an injected stand-in. The test steps the shell's phase the way a real
// background download does and checks that nothing moves (UI-17): the header
// keeps its width when "available" becomes "Restart to update", and the
// reserved install line keeps its height in every phase and language.

const phases: Record<string, unknown> = {
  unsupported: { state: "unsupported", reason: "notMsiInstall" },
  idle: { state: "idle" },
  downloading: { state: "downloading", version: "9.9.9", downloaded: 41_000_000, total: 97_000_000 },
  ready: { state: "ready", version: "9.9.9" },
  failed: { state: "failed", version: "9.9.9", reason: "download" },
};

async function setup(page: Page, theme: string, language: string, background = true) {
  await page.route("https://api.github.com/**", (route) => route.abort());
  await page.addInitScript(
    ({ theme, language, background, start }) => {
      localStorage.setItem("audiorouter.ui.theme", theme);
      localStorage.setItem("audiorouter.ui.language", language);
      localStorage.setItem("audiorouter.ui.update-check-enabled", "on");
      localStorage.setItem("audiorouter.ui.update-background-download", background ? "on" : "off");
      localStorage.removeItem("audiorouter.ui.update-check");
      const chosen = localStorage.getItem("test.update-phase");
      const shell = { phase: (chosen ? JSON.parse(chosen) : start) as unknown, calls: [] as string[] };
      Object.assign(window, {
        __updateShell: shell,
        __updateCheckReleases: [
          { tag_name: "v9.9.9", draft: false, prerelease: true, assets: [{ name: "AudioRouter_9.9.9_x64.msi" }] },
        ],
        __TAURI_INTERNALS__: {
          invoke: async (command: string) => {
            shell.calls.push(command);
            if (command === "update_cancel") shell.phase = { state: "idle" };
            return command.startsWith("update_") ? shell.phase : undefined;
          },
        },
      });
    },
    { theme, language, background, start: phases.downloading },
  );
  await page.goto("/route-harness.html");
}

async function setPhase(page: Page, name: string) {
  await page.evaluate((phase) => {
    (window as unknown as { __updateShell: { phase: unknown } }).__updateShell.phase = phase;
  }, phases[name]);
}

type Messages = { [key: string]: string | Messages };
function message(language: string, key: string): string {
  const file = new URL(`../src/i18n/locales/${language}.json`, import.meta.url);
  let value: string | Messages = (JSON.parse(readFileSync(file, "utf8")) as { messages: Messages }).messages;
  for (const part of key.split(".")) value = (value as Messages)[part];
  return value as string;
}

/** Settings → New versions, by its labels in the page's language. */
async function openVersionSettings(page: Page, language: string) {
  const pages = page.getByRole("tablist", { name: message(language, "workbench.settingsPages") });
  if (!(await pages.isVisible()))
    await page.getByRole("button", { name: message(language, "workbench.settings"), exact: true }).click();
  const tab = pages.getByRole("tab", { name: message(language, "settingsPages.versions"), exact: true });
  await tab.click();
  await expect(tab).toHaveAttribute("aria-selected", "true");
}

const box = async (page: Page, selector: string) => {
  const found = await page.locator(selector).boundingBox();
  if (!found) throw new Error(`${selector} has no box`);
  return found;
};

for (const theme of ["dark", "light", "high-contrast"]) {
  for (const language of ["en", "fr", "pl", "ru", "tr", "zh-Hans"]) {
    test(`background update never moves the header or the panel (${theme}, ${language})`, async ({
      page,
    }, testInfo) => {
      await setup(page, theme, language);
      const line = page.locator(".topbar .app-version-line");
      const slot = line.locator(".update-slot");
      await expect(slot).toHaveAttribute("data-staged", "false");
      const before = await box(page, ".topbar .app-version-line .update-slot");
      const lineBefore = await box(page, ".topbar .app-version-line");
      await page.locator(".topbar").screenshot({ path: testInfo.outputPath(`header-downloading.png`) });

      // The poll picks up the finished download.
      await setPhase(page, "ready");
      await expect(slot).toHaveAttribute("data-staged", "true", { timeout: 5000 });
      const after = await box(page, ".topbar .app-version-line .update-slot");
      const lineAfter = await box(page, ".topbar .app-version-line");
      expect(after).toEqual(before);
      expect(lineAfter).toEqual(lineBefore);
      await page.locator(".topbar").screenshot({ path: testInfo.outputPath(`header-ready.png`) });

      await openVersionSettings(page, language);
      const panel = page.getByRole("region", { name: /./ }).filter({ has: page.locator(".updates-install") });
      await panel.scrollIntoViewIfNeeded();
      const install = panel.locator(".updates-install");
      const heights = new Set<number>();
      for (const name of ["ready", "downloading", "failed", "idle", "unsupported"]) {
        // The page reads the shell's phase when it starts, so start in each phase.
        await page.evaluate((phase) => localStorage.setItem("test.update-phase", JSON.stringify(phase)), phases[name]);
        await page.reload();
        await openVersionSettings(page, language);
        await panel.scrollIntoViewIfNeeded();
        await expect(install).toHaveAttribute("data-install", name);
        heights.add(Math.round((await install.boundingBox())!.height));
        heights.add(Math.round((await panel.boundingBox())!.height) * 1000);
        await panel.screenshot({ path: testInfo.outputPath(`panel-${name}.png`) });
      }
      // One install-line height and one panel height across every phase.
      expect(heights.size, [...heights].join(", ")).toBe(2);
      if (language === "en") expect(await lowContrastText(page, "New versions")).toEqual([]);
    });
  }
}

test("with background downloads off the header is the plain notice and nothing downloads", async ({ page }) => {
  await setup(page, "dark", "en", false);
  const line = page.locator(".topbar .app-version-line");
  await expect(line.getByRole("button", { name: "9.9.9 available" })).toBeVisible();
  await expect(line.locator(".update-slot")).toHaveCount(0);
  const calls = await page.evaluate(
    () => (window as unknown as { __updateShell: { calls: string[] } }).__updateShell.calls,
  );
  expect(calls).toContain("update_cancel");
  expect(calls).not.toContain("update_prepare");
  await openVersionSettings(page, "en");
  await expect(page.getByRole("checkbox", { name: "Download new versions in the background" })).not.toBeChecked();
});
