import { test, expect } from "./browser-test";

const site = new URL("../../site/", import.meta.url);

// Release notes come from GitHub at view time and carry strings with no break
// points (an installer's SHA-256, long file names, bare URLs). One of them made
// every release card wider than a phone screen.
const unbreakable = "91aa8e349584780dd9b51d3fb8060f976565b8b5f40803f55638a0109aa573e4";

for (const prefix of ["", "fr/", "zh-hans/", "pl/", "ru/", "tr/"])
  test(`${prefix}releases.html keeps long release notes inside a phone screen`, async ({ page }) => {
    await page.route("https://**", (route) => route.abort());
    await page.route("https://api.github.com/**", (route) =>
      route.fulfill({
        headers: { "access-control-allow-origin": "*" },
        json: [
          {
            name: `AudioRouter ${unbreakable}`,
            tag_name: "v9.9.9",
            html_url: "https://github.com/example/releases/v9.9.9",
            published_at: "2026-01-01T00:00:00Z",
            prerelease: true,
            draft: false,
            assets: [],
            body: `## Download\n\nThe SHA-256 is \`${unbreakable}\`.\n\n- ${unbreakable}${unbreakable}`,
          },
        ],
      }),
    );
    await page.setViewportSize({ width: 360, height: 800 });
    await page.goto(new URL(`${prefix}releases.html`, site).href);
    await expect(page.locator(".release-body code")).toHaveText(unbreakable);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBeLessThanOrEqual(0);
  });
