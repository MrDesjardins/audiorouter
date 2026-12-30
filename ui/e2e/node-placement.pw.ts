import { test, expect } from "./browser-test";
import { demoSession } from "../src/fixtures";

test("First library addition preserves an empty canvas camera", async ({ page }) => {
  await page.addInitScript(
    (session) => {
      Object.assign(window, { __routeFixtureSession: session });
    },
    { ...demoSession, nodes: [], edges: [] },
  );
  await page.goto("/route-harness.html");
  const viewport = page.locator(".react-flow__viewport");
  await expect(page.locator(".react-flow__pane")).toBeVisible();
  await expect(page.locator(".react-flow__node")).toHaveCount(0);
  const camera = await viewport.evaluate((el) => el.style.transform);
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Gain", { exact: true }) })
    .click();
  await expect(page.locator(".new-tool")).toBeVisible();
  await page.waitForTimeout(350);
  expect(await viewport.evaluate((el) => el.style.transform)).toBe(camera);
});

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Library adds a centered card without moving the camera in ${theme}`, async ({ page }, testInfo) => {
    await page.addInitScript((value) => localStorage.setItem("audiorouter.ui.theme", value), theme);
    await page.goto("/route-harness.html");
    const pane = page.locator(".react-flow__pane");
    await expect(page.locator(".react-flow__node").first()).toBeVisible();
    await pane.hover({ position: { x: 30, y: 30 } });
    await page.mouse.wheel(0, 350);
    await page.waitForTimeout(500);
    const viewport = page.locator(".react-flow__viewport");
    const camera = await viewport.evaluate((el) => el.style.transform);
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText("Gain", { exact: true }) })
      .click();
    const card = page.locator(".react-flow__node.new-tool");
    await expect(card).toBeVisible();
    await expect
      .poll(async () => {
        const box = (await card.boundingBox())!;
        const view = (await pane.boundingBox())!;
        return Math.hypot(
          box.x + box.width / 2 - view.x - view.width / 2,
          box.y + box.height / 2 - view.y - view.height / 2,
        );
      })
      .toBeLessThan(2);
    expect(await viewport.evaluate((el) => el.style.transform)).toBe(camera);
    const box = (await card.boundingBox())!;
    await page.screenshot({
      path: testInfo.outputPath(`new-${theme}.png`),
      clip: { x: box.x - 16, y: box.y - 16, width: box.width + 32, height: box.height + 32 },
    });
    await card.click();
    await expect(card).toHaveCount(0);
    await page.getByRole("tab", { name: "Tools", exact: true }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText("Gain", { exact: true }) })
      .press("Enter");
    await expect(card).toBeFocused();
    const second = (await card.boundingBox())!;
    const first = (await page.getByTestId("rf__node-gain-1").boundingBox())!;
    expect(
      second.x >= first.x + first.width ||
        first.x >= second.x + second.width ||
        second.y >= first.y + first.height ||
        first.y >= second.y + second.height,
    ).toBe(true);
    await page.keyboard.press("ArrowRight");
    await expect(card).toHaveCount(0);
  });
}
