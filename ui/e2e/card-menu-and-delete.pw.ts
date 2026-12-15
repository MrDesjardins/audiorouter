import { expect, test } from "./browser-test";
import { fitCanvas, setColorTheme } from "./workbench";

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`${theme}: × asks first, and right-click turns Bypass and Enabled on and off`, async ({ page }, info) => {
    await page.goto("/route-harness.html");
    await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
    await setColorTheme(page, theme);
    await fitCanvas(page);
    const cards = page.locator(".react-flow__node");
    const count = await cards.count();
    const card = cards.nth(1);
    const remove = card.locator(".flow-node-delete");

    const before = await card.boundingBox();
    await remove.dblclick();
    await expect(remove).toHaveClass(/is-armed/);
    await expect(cards).toHaveCount(count);
    expect(await card.boundingBox()).toEqual(before);
    // The question fills the title row: no clipped name beside it, no clipped text in it.
    const ask = card.locator(".flow-node-delete-confirm");
    const row = (await card.locator(".flow-node-title").boundingBox())!;
    await expect.poll(async () => Math.round((await ask.boundingBox())!.width)).toBe(Math.round(row.width));
    expect(await ask.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(0);
    await page.screenshot({ path: info.outputPath(`${theme}-delete-asks.png`) });
    await page.mouse.move(5, 5);
    await expect(remove).not.toHaveClass(/is-armed/);

    const open = async () => {
      await card.locator(".flow-node-title strong").click({ button: "right" });
      return page.getByRole("menu", { name: "Tool actions" });
    };
    let menu = await open();
    await expect(menu.getByRole("menuitemcheckbox", { name: "Enabled" })).toHaveAttribute("aria-checked", "true");
    await page.screenshot({ path: info.outputPath(`${theme}-menu.png`) });
    await menu.getByRole("menuitemcheckbox", { name: "Bypass" }).click();
    await expect(menu).toHaveCount(0);
    menu = await open();
    await expect(menu.getByRole("menuitemcheckbox", { name: "Bypass" })).toHaveAttribute("aria-checked", "true");
    await menu.getByRole("menuitemcheckbox", { name: "Enabled" }).click();
    await page.getByRole("tab", { name: "Properties", exact: true }).click();
    await expect(page.getByLabel("Enabled", { exact: true })).not.toBeChecked();
    await expect(page.getByLabel("Bypass", { exact: true })).toBeChecked();

    await remove.click();
    await page.waitForTimeout(600);
    await ask.click({ position: { x: 12, y: 12 } });
    await expect(cards).toHaveCount(count - 1);
  });
}
