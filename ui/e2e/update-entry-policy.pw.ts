import { RELEASES_API } from "../src/updateCheck";
import { expect, test } from "./browser-test";

test("the desktop entry policy allows the public release check", async ({ page }) => {
  await page.route(RELEASES_API, (route) =>
    route.fulfill({
      json: [],
      headers: { "access-control-allow-origin": "*" },
    }),
  );
  await page.goto("/index.html");
  const status = await page.evaluate(async (url) => {
    const response = await fetch(url, {
      headers: { Accept: "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28" },
      credentials: "omit",
      referrerPolicy: "no-referrer",
    });
    return response.status;
  }, RELEASES_API);
  expect(status).toBe(200);
});
