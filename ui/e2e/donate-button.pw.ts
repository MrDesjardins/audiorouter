import { expect, test } from "./browser-test";

// The Donate button sits beside the version in the top bar. It must not crowd
// the session name, push the top bar taller, or leave the window sideways.
for (const theme of ["dark", "light", "high-contrast"]) {
  for (const viewport of [
    { width: 1440, height: 1000 },
    { width: 640, height: 690 },
  ]) {
    test(`Donate opens GitHub Sponsors and fits the top bar in ${theme} at ${viewport.width}`, async ({
      page,
    }, testInfo) => {
      await page.setViewportSize(viewport);
      await page.addInitScript((t) => localStorage.setItem("audiorouter.ui.theme", t), theme);
      await page.goto("/route-harness.html");
      await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");

      const topbar = page.locator(".topbar");
      const donate = topbar.getByRole("button", { name: "Donate", exact: true });
      await expect(donate).toBeVisible();
      await expect(donate).toHaveAttribute("title", /GitHub Sponsors/);

      const box = (await donate.boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(24);
      expect(box.width).toBeGreaterThanOrEqual(24);
      // Its centre hits the button itself, not a neighbour drawn over it.
      const hit = await page.evaluate(
        ({ x, y }) => document.elementFromPoint(x, y)?.closest("button")?.textContent?.trim(),
        { x: box.x + box.width / 2, y: box.y + box.height / 2 },
      );
      expect(hit).toBe("Donate");

      const session = (await topbar.locator(".header-session-name").boundingBox())!;
      expect(box.y + box.height).toBeLessThanOrEqual(session.y + 1);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      // The button adds at most its row's extra height to the top bar.
      const withButton = (await topbar.boundingBox())!.height;
      // A CSS locator: once hidden, the button has no role to find it by.
      const raw = topbar.locator(".header-donation");
      await raw.evaluate((element) => ((element as HTMLElement).style.display = "none"));
      const withoutButton = (await topbar.boundingBox())!.height;
      await raw.evaluate((element) => ((element as HTMLElement).style.display = ""));
      // A 24 px button beside a ~15 px version line.
      expect(withButton - withoutButton).toBeLessThanOrEqual(10);
      await page.screenshot({ path: testInfo.outputPath(`${theme}-${viewport.width}-topbar.png`) });

      // Without the desktop shell it opens a new tab, never this window.
      await page.evaluate(() => {
        (window as unknown as { __opened: unknown[] }).__opened = [];
        window.open = (...args: unknown[]) => {
          (window as unknown as { __opened: unknown[] }).__opened.push(args);
          return null;
        };
      });
      await donate.click();
      const opened = await page.evaluate(() => (window as unknown as { __opened: unknown[] }).__opened);
      expect(opened).toEqual([["https://github.com/sponsors/MrDesjardins", "_blank", "noopener,noreferrer"]]);
      expect(page.url()).toContain("/route-harness.html");
    });
  }
}
