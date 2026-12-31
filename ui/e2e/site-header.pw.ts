import { test, expect, type Page } from "./browser-test";
const site = new URL("../../site/", import.meta.url);

// The header wrap is capped at 1160 px while the nav gap used to grow with the
// viewport, so on wide screens the last entry ("Manual") slid under the Download
// button. These widths cover the original failure (1440, 1600, 1920) and the
// 1180/1181 fold boundary.
const WIDE = [1181, 1200, 1280, 1366, 1440, 1600, 1920, 2560];
const FOLDED = [1180, 1024, 800, 620, 360];
const locales = [
  { prefix: "", name: "en" },
  { prefix: "fr/", name: "fr" },
  { prefix: "zh-hans/", name: "zh-Hans" },
  { prefix: "pl/", name: "pl" },
  { prefix: "ru/", name: "ru" },
  { prefix: "tr/", name: "tr" },
];

type HeaderMetrics = {
  navVisible: boolean;
  toggleVisible: boolean;
  overflow: number;
  gapToDownload: number | null;
  lastLabel: string | null;
  scroll: boolean;
};

const measure = (page: Page): Promise<HeaderMetrics> =>
  page.evaluate(() => {
    const nav = document.querySelector(".topbar nav");
    const links = nav ? [...nav.querySelectorAll("a")] : [];
    const last = links.at(-1);
    const download = document.querySelector(".topbar .nav-download");
    const toggle = document.querySelector(".topbar .menu-toggle");
    return {
      navVisible: !!nav && getComputedStyle(nav).display !== "none",
      toggleVisible: !!toggle && getComputedStyle(toggle).display !== "none",
      overflow: nav ? nav.scrollWidth - nav.clientWidth : 0,
      gapToDownload:
        last && download
          ? Math.round(download.getBoundingClientRect().left - last.getBoundingClientRect().right)
          : null,
      lastLabel: last ? (last.textContent?.trim() ?? null) : null,
      scroll: document.documentElement.scrollWidth > innerWidth,
    };
  });

test("the top menu stays beside Download on wide screens and folds into the menu button below 1181 px", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await page.route("https://**", (route) => route.abort());
  for (const { prefix, name } of locales) {
    await page.goto(new URL(prefix + "index.html", site).href);
    for (const width of WIDE) {
      await page.setViewportSize({ width, height: 900 });
      const m = await measure(page);
      expect(m.navVisible, `${name} ${width} px: the nav is inline`).toBe(true);
      expect(m.toggleVisible, `${name} ${width} px: no menu button while inline`).toBe(false);
      expect(m.overflow, `${name} ${width} px: the nav fits its box`).toBeLessThanOrEqual(1);
      expect(m.gapToDownload, `${name} ${width} px: "${m.lastLabel}" must end left of Download`).toBeGreaterThan(0);
      expect(m.scroll, `${name} ${width} px: no page scrollbar`).toBe(false);
    }
    for (const width of FOLDED) {
      await page.setViewportSize({ width, height: 900 });
      const m = await measure(page);
      expect(m.navVisible, `${name} ${width} px: the nav folds away`).toBe(false);
      expect(m.toggleVisible, `${name} ${width} px: the menu button shows`).toBe(true);
      expect(m.scroll, `${name} ${width} px: no page scrollbar`).toBe(false);
      await page.locator(".topbar .menu-toggle").click();
      await expect(page.locator(".topbar nav")).toBeVisible();
      const open = await page.evaluate(() => {
        const nav = document.querySelector(".topbar nav");
        const links = nav ? [...nav.querySelectorAll("a")] : [];
        return {
          count: links.length,
          stacked: links.every((link, i) => {
            if (!i) return true;
            return link.getBoundingClientRect().top >= links[i - 1].getBoundingClientRect().bottom - 1;
          }),
          scroll: document.documentElement.scrollWidth > innerWidth,
        };
      });
      expect(open.count, `${name} ${width} px: every entry is in the open menu`).toBe(11);
      expect(open.stacked, `${name} ${width} px: open menu entries stack`).toBe(true);
      expect(open.scroll, `${name} ${width} px: open menu adds no scrollbar`).toBe(false);
      await page.locator(".topbar .menu-toggle").click();
      await expect(page.locator(".topbar nav")).toBeHidden();
    }
  }
});
