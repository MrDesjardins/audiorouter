import { expect, test } from "./browser-test";
import { fitCanvas } from "./workbench";

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`${theme}: narrow canvas Delete targets stay usable before and after Fit`, async ({ page }) => {
    await page.setViewportSize({ width: 640, height: 690 });
    await page.addInitScript((value) => localStorage.setItem("audiorouter.ui.theme", value), theme);
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
    const targets = page.locator(".flow-node-delete");
    await expect(targets).toHaveCount(3);
    const minimum = () =>
      targets.evaluateAll((buttons) =>
        Math.min(
          ...buttons.map((button) => {
            const box = button.getBoundingClientRect();
            return Math.min(box.width, box.height);
          }),
        ),
      );
    await expect.poll(minimum).toBeGreaterThanOrEqual(24);
    await fitCanvas(page);
    expect(await minimum()).toBeGreaterThanOrEqual(24);
  });

  test(`${theme}: the French Properties status fits and switch states stay beside their controls`, async ({
    page,
  }, info) => {
    await page.addInitScript((value) => {
      localStorage.setItem("audiorouter.ui.theme", value);
      localStorage.setItem("audiorouter.ui.language", "fr");
      localStorage.setItem("audiorouter.ui.first-run-done", "1");
    }, theme);
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
    await page.getByTestId("rf__node-mic").locator(".flow-node-title").click();
    await page.getByRole("tab", { name: "Propriétés", exact: true }).click();
    const status = page.locator(".node-property-status");
    await expect(status).toHaveText("Aucun périphérique");
    for (const width of [1440, 720]) {
      await page.setViewportSize({ width, height: width === 1440 ? 1000 : 500 });
      expect(
        await status.evaluate((element) => {
          const text = document.createRange();
          text.selectNodeContents(element);
          const bounds = text.getBoundingClientRect();
          const badge = element.getBoundingClientRect();
          return bounds.right <= badge.right && bounds.left >= badge.left;
        }),
      ).toBe(true);
      const flags = page.locator(".inspector-flag");
      await expect(flags).toHaveCount(2);
      for (const flag of await flags.all()) {
        const gap = await flag.evaluate((element) => {
          const button = element.querySelector("input")!.getBoundingClientRect();
          const state = element.querySelector(".inspector-flag-state")!.getBoundingClientRect();
          return state.left - button.right;
        });
        expect(gap).toBeGreaterThanOrEqual(0);
        expect(gap).toBeLessThanOrEqual(12);
      }
      await page.screenshot({ path: info.outputPath(`properties-${theme}-${width}.png`) });
    }
  });
}
