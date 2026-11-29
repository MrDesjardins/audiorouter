import { expect, test } from "./browser-test";
import { setColorTheme } from "./workbench";

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`${theme}: the canvas owns the background`, async ({ page }, testInfo) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/route-harness.html");
    await setColorTheme(page, theme);
    const canvas = page.locator(".session-flow-canvas");
    const flow = canvas.locator(".react-flow");
    // WebView can resolve React Flow's light-dark() fallback to its dark color.
    await flow.evaluate((element) => {
      element.style.colorScheme = "dark";
    });
    await expect(flow).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    await expect(flow.locator(".react-flow__background")).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    if (theme === "light") {
      await expect(canvas).toHaveCSS("background-color", "rgb(238, 241, 246)");
      await expect(canvas).toHaveCSS("background-image", /radial-gradient/);
    }
    if (theme === "high-contrast") {
      await expect(canvas).toHaveCSS("background-color", "rgb(0, 0, 0)");
    }
    await canvas.screenshot({ path: testInfo.outputPath(`${theme}-canvas.png`) });
  });
}
