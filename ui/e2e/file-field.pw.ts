import { expect, test } from "./browser-test";
import { openSettings } from "./workbench";

// The browser's own file button is hidden behind translated words, so a real
// click on those words has to reach the input underneath.
test("clicking the drawn file button opens the file dialog", async ({ page }) => {
  await page.goto("/route-harness.html");
  await openSettings(page, "Appearance");
  const field = page.locator(".file-field", { has: page.getByLabel("Import theme file") });
  const button = field.locator(".file-field-button");
  await button.scrollIntoViewIfNeeded();
  const box = (await button.boundingBox())!;
  const chooser = page.waitForEvent("filechooser");
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  expect(await (await chooser).element().getAttribute("aria-label")).toBe("Import theme file");
});

for (const language of ["en", "fr", "ru", "pl", "tr", "zh-Hans"])
  test(`the file picker fits the narrow Properties panel in ${language}`, async ({ page }, info) => {
    await page.goto("/route-harness.html");
    await page.getByRole("tab", { name: "Tools", exact: true }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText("Audio file", { exact: true }) })
      .click();
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(language);
    await expect(page.locator("html")).toHaveAttribute("lang", language);
    await page.locator(".settings-back").click();
    await page.getByTestId("rf__node-audioFile-1").locator(".flow-node-title").click();
    const field = page.locator(".main-content > .inspector .file-field");
    await field.scrollIntoViewIfNeeded();
    const overflow = await field.evaluate((element) => {
      const face = element.querySelector<HTMLElement>(".file-field-face")!;
      const frame = element.querySelector("input")!.getBoundingClientRect();
      const parts = [...face.children].map((part) => part.getBoundingClientRect());
      return {
        words: face.scrollWidth - face.clientWidth,
        outside: parts.filter((part) => part.top < frame.top || part.bottom > frame.bottom).length,
      };
    });
    expect(overflow).toEqual({ words: 0, outside: 0 });
    await field.locator("..").screenshot({ path: info.outputPath(`${language}.png`) });
  });
