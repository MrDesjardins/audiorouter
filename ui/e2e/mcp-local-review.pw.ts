import { openSettings, setColorTheme } from "./workbench";
import { expect, test } from "./browser-test";

test("local MCP setup keeps status slots stable across checks and themes", async ({ page }, testInfo) => {
  await page.addInitScript(() => {
    const state = window as typeof window & {
      __routeFixtureMcpClients: { clientId: string; role: string; revoked: boolean; allowRecording: boolean }[];
      __routeFixtureMcpGrants: string[];
      __mcpActivity: Record<string, unknown>[];
      __mcpBackendStatus: "armed" | "verified" | "revoked";
      __checked: number;
    };
    state.__routeFixtureMcpClients = [
      { clientId: "audiorouter-local", role: "observer", revoked: false, allowRecording: false },
    ];
    state.__routeFixtureMcpGrants = [];
    state.__mcpActivity = [];
    state.__mcpBackendStatus = "armed";
    state.__checked = 0;
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      value: {
        invoke: async (command: string, args?: { clientId?: string; attempt?: string }) => {
          if (command === "mcp_setup_info")
            return {
              cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
              cliAvailable: true,
              localVerificationAvailable: true,
              coworkPluginAvailable: true,
              databasePath: "C:\\AudioRouter\\main.sqlite",
              pipeName: "\\\\.\\pipe\\audiorouter-control",
              transport: "stdio",
            };
          if (command === "mcp_tunnel_status")
            return { status: "notConfigured", configured: false, tunnelId: null, runtimeAvailable: false };
          if (command === "mcp_activity_list") return state.__mcpActivity;
          if (command === "mcp_local_verification" && args?.clientId === "audiorouter-local") {
            if (!args.attempt) return { status: "armed", attempt: "fixture" };
            if (args.attempt === "fixture") return { status: state.__mcpBackendStatus };
          }
          if (command === "backend_diagnostics_list") return [];
          if (command === "mcp_check_local_access") {
            await new Promise((resolve) => setTimeout(resolve, 300));
            state.__checked += 1;
            return null;
          }
          return null;
        },
      },
    });
  });
  await page.goto("/route-harness.html");
  await openSettings(page, "AI assistants (MCP)");
  const setup = page.locator(".local-assistant-setup");
  await expect(setup).toBeVisible();
  const before = await setup.evaluate((element) => element.getBoundingClientRect().height);

  await page.getByRole("button", { name: "Check local access" }).click();
  await expect(page.getByText(/A local MCP request succeeded/)).toBeVisible();
  expect(await setup.evaluate((element) => element.getBoundingClientRect().height)).toBe(before);

  await page.getByRole("button", { name: "Verify assistant connection" }).click();
  await expect(page.getByText(/Waiting for audiorouter-local/)).toBeVisible();
  await page.evaluate(() => {
    (window as typeof window & { __mcpActivity: Record<string, unknown>[] }).__mcpActivity = [
      {
        timeUnixMs: Date.now(),
        clientId: "audiorouter-local",
        tool: "list_sessions",
        argumentFields: [],
        outcome: "ok",
        errorKind: null,
      },
    ];
  });
  await expect(page.getByText(/Waiting for audiorouter-local/)).toBeVisible();
  await page.evaluate(() => {
    (window as typeof window & { __mcpBackendStatus: string }).__mcpBackendStatus = "verified";
  });
  await expect(page.getByText(/fresh list_sessions request/)).toBeVisible({ timeout: 8000 });
  expect(await setup.evaluate((element) => element.getBoundingClientRect().height)).toBe(before);

  await page.evaluate(() => {
    (window as typeof window & { __mcpBackendStatus: string }).__mcpBackendStatus = "revoked";
  });
  await expect(page.getByText(/Authorize it again under Client permissions/)).toBeVisible();
  await expect(page.getByText(/fresh list_sessions request/)).toHaveCount(0);
  expect(await setup.evaluate((element) => element.getBoundingClientRect().height)).toBe(before);

  for (const theme of ["dark", "light", "high-contrast"]) {
    await setColorTheme(page, theme);
    await setup.screenshot({ path: testInfo.outputPath(`mcp-local-${theme}.png`) });
    expect(await setup.evaluate((element) => element.getBoundingClientRect().height)).toBe(before);
  }

  const permissions = page.getByRole("button", { name: "Set client permissions" });
  const clientId = page.getByRole("textbox", { name: "New client ID" });
  await permissions.click();
  await expect(clientId).toHaveValue("audiorouter-local");
  await clientId.fill("different-client");
  await permissions.click();
  await expect(clientId).toHaveValue("audiorouter-local");
  await page.getByRole("button", { name: "Authorize client" }).click();
  await expect(clientId).toHaveValue("");
  await permissions.click();
  await expect(clientId).toHaveValue("audiorouter-local");
  expect(
    await page.evaluate(
      () => (window as typeof window & { __routeFixtureMcpGrants: string[] }).__routeFixtureMcpGrants,
    ),
  ).toEqual(["audiorouter-local:observer"]);
});
