import { setColorTheme } from "./workbench";
import path from "node:path";
import { gamingPc, streamerVoice, streamingPc } from "./shot-scenes";
import { test, expect } from "./real-backend";

// Renders the README screenshots in docs/images from realistic sessions.
// Opt-in: set AUDIOROUTER_README_SHOTS=1 and run this file with Playwright.
const out = path.resolve("../docs/images");

test.skip(!process.env.AUDIOROUTER_README_SHOTS, "README screenshots are generated on request");
test.setTimeout(120_000);
test("README screenshots", async ({ page, backend }) => {
  for (const [index, session] of [streamerVoice(), gamingPc(), streamingPc()].entries()) {
    await backend.call("sessions.create", { session, idempotencyKey: `readme-${index}` });
  }
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.goto("/backend-harness.html");
  await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
  const open = async (name: string) => {
    await page.getByRole("tab", { name: "Session", exact: true }).click();
    await page.getByRole("combobox", { name: "Choose session" }).selectOption({ label: name });
    await expect(page.getByRole("heading", { name, exact: true })).toBeVisible();
    await page.getByRole("button", { name: "Arrange" }).click();
    await page.waitForTimeout(400);
  };
  const shot = (file: string) => page.screenshot({ path: path.join(out, file) });

  await open("Streamer voice chain");
  await page.getByRole("tab", { name: "Tools", exact: true }).click();
  await shot("streamer-voice-chain.png");
  await page.getByText("Voice EQ", { exact: true }).first().click();
  await page.getByRole("tab", { name: "Properties", exact: true }).click();
  await page.locator(".main-content > .inspector").evaluate((element) => element.scrollTo(0, 0));
  await page.locator(".advanced-eq").scrollIntoViewIfNeeded();
  await shot("advanced-eq.png");

  await open("Gaming PC → streaming PC");
  await page.getByText("To streaming PC", { exact: true }).first().click();
  await page.getByRole("tab", { name: "Properties", exact: true }).click();
  await shot("gaming-pc-network-send.png");

  await open("Streaming PC: receive and record");
  await setColorTheme(page, "light");
  await page.getByRole("tab", { name: "Session", exact: true }).click();
  await shot("streaming-pc-light.png");
  await setColorTheme(page, "dark");
});
