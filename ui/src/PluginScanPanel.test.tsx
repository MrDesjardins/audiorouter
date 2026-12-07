/** @vitest-environment jsdom */
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { PluginScanPanel, PluginToolsGroup } from "./PluginPanels";
import { createDisconnectedBackend } from "./backend";
import { demoSession } from "./fixtures";
import { applyLanguage } from "./i18n";

afterEach(async () => {
  cleanup();
  await applyLanguage("en");
});

it("associates folder and file refusals with the submitted fields and keeps both inputs", async () => {
  const backend = {
    ...createDisconnectedBackend(demoSession),
    connected: true,
    scanPlugins: vi.fn().mockRejectedValue(new Error("invalidRoot: test fixture")),
    inspectPlugin: vi
      .fn()
      .mockResolvedValue({ path: "C:/Plugins/missing.vst3", errorCode: "missing", error: "missing" }),
  };
  render(<PluginScanPanel backend={backend} />);
  const folder = screen.getByLabelText<HTMLInputElement>("Plugin folder");
  const file = screen.getByLabelText<HTMLInputElement>("Plugin file");
  fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
  expect(folder.getAttribute("aria-invalid")).toBe("true");
  expect(document.getElementById(folder.getAttribute("aria-describedby")!)?.textContent).toMatch(/Choose a folder/);
  fireEvent.change(folder, { target: { value: "C:/Missing" } });
  fireEvent.change(file, { target: { value: "C:/Plugins/missing.vst3" } });
  fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
  await waitFor(() => expect(folder.getAttribute("aria-invalid")).toBe("true"));
  fireEvent.click(screen.getByRole("button", { name: "Inspect path" }));
  await waitFor(() => expect(file.getAttribute("aria-invalid")).toBe("true"));
  expect(folder.value).toBe("C:/Missing");
  expect(file.value).toBe("C:/Plugins/missing.vst3");
  expect(document.getElementById(file.getAttribute("aria-describedby")!)?.textContent).not.toBe("missing");
});

it("reports failed standard scans instead of claiming zero plugins were found", async () => {
  const backend = {
    ...createDisconnectedBackend(demoSession),
    connected: true,
    scanPlugins: vi.fn().mockRejectedValue(new Error("tooManyCandidates: scan the vendor folder separately")),
  };
  render(
    <PluginToolsGroup
      backend={backend}
      connected
      search=""
      refreshKey={false}
      onAdd={() => {}}
      onOpenPicker={() => {}}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Scan standard folders" }));
  await waitFor(() => expect(screen.getByText(/Plugin scan failed for/)).toBeTruthy());
  expect(screen.getByRole("button", { name: "Copy error" })).toBeTruthy();
});

it("marks a pending scan busy, disables competing actions and retains its directory after failure", async () => {
  let reject!: (error: Error) => void;
  const scanPlugins = vi.fn(
    () =>
      new Promise<never>((_, fail) => {
        reject = fail;
      }),
  );
  const backend = { ...createDisconnectedBackend(demoSession), connected: true, scanPlugins };
  render(<PluginScanPanel backend={backend} />);
  fireEvent.change(screen.getByLabelText("Plugin folder"), { target: { value: "C:\\Plugins" } });
  fireEvent.click(screen.getByRole("button", { name: "Scan directory" }));
  for (const name of ["Scan directory", "Load last scan", "Retry scan", "Inspect path"]) {
    expect((screen.getByRole("button", { name }) as HTMLButtonElement).disabled).toBe(true);
  }
  expect(screen.getByRole("region", { name: "Plugin scan" }).getAttribute("aria-busy")).toBe("true");
  reject(new Error("Scan refused"));
  await waitFor(() => expect(screen.getByText(/Scan refused/)).toBeTruthy());
  expect((screen.getByLabelText("Plugin folder") as HTMLInputElement).value).toBe("C:\\Plugins");
  expect((screen.getByRole("button", { name: "Retry scan" }) as HTMLButtonElement).disabled).toBe(false);
  expect(scanPlugins).toHaveBeenCalledTimes(1);
});

it("offers one plugin guide for the whole list, not a misleading copy per plugin", async () => {
  const entry = (name: string) => ({
    path: `C:/VST3/${name}.vst3`,
    identity: {
      path: `C:/VST3/${name}.vst3`,
      binaryPath: `C:/VST3/${name}.vst3`,
      sha256: name,
      format: "vst3",
      compatibility: "supportedVst3X64",
      role: "effect",
    },
  });
  const pluginInventory = vi.fn(async () => ({
    inventories: [{ directory: "C:/VST3", entries: [entry("alpha"), entry("beta")] }],
  }));
  const backend = { ...createDisconnectedBackend(demoSession), connected: true, pluginInventory } as never;
  render(
    <PluginToolsGroup
      backend={backend}
      connected
      search=""
      refreshKey={false}
      onAdd={() => {}}
      onOpenPicker={() => {}}
    />,
  );
  await waitFor(() => expect(screen.getByText("beta")).toBeTruthy());
  const guides = screen.getAllByRole("link", { name: /guide/i });
  expect(guides.map((link) => link.getAttribute("aria-label"))).toEqual(["Open VST plugin guide"]);
});

it("names the plugin guide in the selected language", async () => {
  await applyLanguage("zh-Hans");
  const backend = {
    ...createDisconnectedBackend(demoSession),
    connected: true,
    pluginInventory: vi.fn(async () => ({ inventories: [] })),
  } as never;
  render(
    <PluginToolsGroup
      backend={backend}
      connected
      search=""
      refreshKey={false}
      onAdd={() => {}}
      onOpenPicker={() => {}}
    />,
  );
  await waitFor(() =>
    expect(screen.getAllByRole("link", { name: /指南/ }).map((link) => link.getAttribute("aria-label"))).toEqual([
      "打开VST 插件指南",
    ]),
  );
});
