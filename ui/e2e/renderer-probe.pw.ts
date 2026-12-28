import { test, expect, initialSession } from "./real-backend";
import { simulateMeters } from "../../tools/quality/webview-health.mjs";

test("nightly renderer load drives live diagnostics through the injected transport without starting devices", async ({
  page,
  backend,
}) => {
  await page.addInitScript((sessionId) => {
    window.__AUDIO_ROUTER_HOST__ = {
      sessionId,
      transport: {
        send: async (request: unknown) =>
          (await fetch("/__e2e_rpc", { method: "POST", body: JSON.stringify(request) })).json(),
      },
    };
  }, initialSession.id);
  await page.goto("/index.html");
  const play = page.locator(".topbar").getByRole("button", { name: "Play", exact: true });
  await expect(play).toBeVisible();
  await page.evaluate(simulateMeters);
  const active = page.locator(".react-flow__edges .flow-edge-active").first();
  await expect(active).toBeAttached();
  const reads = () => backend.methods.filter((method) => method === "system.diagnostics").length;
  const before = reads();
  await expect.poll(reads).toBeGreaterThan(before + 10);
  await page.evaluate(() => (window as unknown as { __rendererProbe: { stop(): void } }).__rendererProbe.stop());
  await expect(play).toBeVisible();
  await expect(active).not.toBeAttached();
  expect((await backend.call("status.get")).activeSessionCount).toBe(0);
});
