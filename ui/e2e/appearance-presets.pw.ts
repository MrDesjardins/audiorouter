import { expect, test } from "./browser-test";
import { setColorTheme } from "./workbench";

const presets = [
  ["neon-cyber-punk", "Neon Cyber Punk", "#130c23"],
  ["hacker", "Hacker", "#0a140e"],
  ["golden-olive", "Golden Olive", "#e5dec5"],
] as const;

for (const [id, name, background] of presets) {
  test(`${name} applies to the route and persists after reload`, async ({ page }, testInfo) => {
    await page.goto("/route-harness.html");
    await expect(page.locator(".session-flow-canvas")).toBeVisible();
    await setColorTheme(page, id);
    const app = page.locator(".app-shell.theme-custom");
    await expect(app).toHaveCSS("--ambient-bg", background);
    await page.reload();
    await expect(app).toHaveCSS("--ambient-bg", background);
    await page.getByRole("tab", { name: "Properties", exact: true }).click();
    await expect(page.locator(".session-flow-canvas")).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath(`${id}.png`) });
  });
}
