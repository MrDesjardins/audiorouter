/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useState, type ComponentProps } from "react";
import { Workbench, type WorkbenchTab } from "./Workbench";
import { returnToPropertiesTab } from "./workbenchPanel";

afterEach(cleanup);

it("allows forward Tab to leave Properties after the last control", () => {
  render(
    <>
      <section id="workbench-properties" role="tabpanel" tabIndex={0} onKeyDown={returnToPropertiesTab}>
        <button>Last property</button>
      </section>
      <Workbench {...props} tab="properties" />
      <button>After workbench</button>
    </>,
  );
  const last = screen.getByRole("button", { name: "Last property" });
  vi.spyOn(last, "getClientRects").mockReturnValue([{}] as unknown as DOMRectList);
  last.focus();
  fireEvent.keyDown(last, { key: "Tab" });
  const tab = screen.getByRole("tab", { name: "Properties" });
  expect(document.activeElement).toBe(tab);
  expect(fireEvent.keyDown(tab, { key: "Tab" })).toBe(true);
  expect(document.activeElement).toBe(tab);
  // jsdom does not perform default Tab navigation; lack of preventDefault lets
  // the browser advance beyond the tablist rather than reenter the overlay.
});

it("tabs into the preceding Properties overlay and returns with Shift+Tab", () => {
  render(
    <>
      <section id="workbench-properties" role="tabpanel" tabIndex={0} onKeyDown={returnToPropertiesTab}>
        Properties
      </section>
      <Workbench {...props} tab="properties" />
    </>,
  );
  const tab = screen.getByRole("tab", { name: "Properties" });
  tab.focus();
  fireEvent.keyDown(tab, { key: "Tab" });
  const panel = screen.getByRole("tabpanel");
  expect(document.activeElement).toBe(panel);
  fireEvent.keyDown(panel, { key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(tab);
});

const props: ComponentProps<typeof Workbench> = {
  tab: "tools",
  onTab: vi.fn(),
  tools: [],
  connected: false,
  onAdd: vi.fn(),
  onApplicationPicker: vi.fn(),
  librarySearch: "",
  onLibrarySearch: vi.fn(),
  onNewSession: vi.fn(),
  onDuplicate: vi.fn(),
  onDelete: vi.fn(),
  onDiscard: vi.fn(),
  sessions: [],
  selectedSessionId: "",
  onSelectSession: vi.fn(),
  sessionName: "",
  onNameChange: vi.fn(),
  diagnostics: [],
  backendActivity: [],
  mcpActivity: [],
  mcpClients: [],
  mcpSetupInfo: null,
  mcpTunnelStatus: null,
  onOpenMcpSetupPage: vi.fn(),
  onMcpTunnelConfigure: vi.fn(),
  onMcpTunnelConnect: vi.fn(),
  onMcpTunnelDisconnect: vi.fn(),
  onMcpTunnelForget: vi.fn(),
  clientsPanel: () => null,
  statusContent: <button>Retry check</button>,
  virtualCablesContent: null,
  appsContent: null,
  uiOptionsContent: null,
  recordingContent: null,
  settingsContent: {},
};

function Harness() {
  const [tab, onTab] = useState<WorkbenchTab>("tools");
  return <Workbench {...props} tab={tab} onTab={onTab} />;
}

it("uses one tab stop, wrapping arrows and Home/End with automatic activation", async () => {
  render(<Harness />);
  const tabs = screen.getAllByRole("tab");
  const selected = (index: number) => {
    expect(tabs.filter((tab) => tab.tabIndex === 0)).toEqual([tabs[index]]);
    expect(tabs[index].getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tabs[index]);
  };
  tabs[0].focus();
  fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
  await waitFor(() => selected(4));
  fireEvent.keyDown(tabs[4], { key: "ArrowRight" });
  await waitFor(() => selected(0));
  fireEvent.keyDown(tabs[0], { key: "End" });
  await waitFor(() => selected(4));
  fireEvent.keyDown(tabs[4], { key: "Home" });
  await waitFor(() => selected(0));
  fireEvent.keyDown(tabs[0], { key: "ArrowRight" });
  await waitFor(() => selected(1));
  fireEvent.keyDown(tabs[1], { key: "ArrowRight", ctrlKey: true });
  selected(1);
});

it("associates active panels and keeps focus on tabs and surviving controls across errors", () => {
  const view = render(<Workbench {...props} tab="status" />);
  const status = screen.getByRole("tab", { name: "Status" });
  const panel = screen.getByRole("tabpanel", { name: "Readiness" });
  expect(status.getAttribute("aria-controls")).toBe(panel.id);
  expect(panel.getAttribute("aria-labelledby")).toBe(screen.getByRole("tab", { name: "Readiness" }).id);
  const retry = screen.getByRole("button", { name: "Retry check" });
  retry.focus();
  view.rerender(<Workbench {...props} tab="status" statusHasProblem />);
  expect(document.activeElement).toBe(retry);
  view.rerender(<Workbench {...props} tab="tools" />);
  expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Tools" }));
});

it("does not steal external focus when selection changes", () => {
  const view = render(
    <>
      <button>Canvas action</button>
      <Workbench {...props} />
    </>,
  );
  const outside = screen.getByRole("button", { name: "Canvas action" });
  outside.focus();
  view.rerender(
    <>
      <button>Canvas action</button>
      <Workbench {...props} tab="status" />
    </>,
  );
  expect(document.activeElement).toBe(outside);
});

it("guides the selected local MCP client and explains its current role", async () => {
  const view = render(
    <Workbench
      {...props}
      tab="mcp"
      connected
      mcpSetupInfo={{
        cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
        cliAvailable: true,
        localVerificationAvailable: true,
        databasePath: "C:\\AudioRouter\\main.sqlite",
        pipeName: "\\\\.\\pipe\\audiorouter-control",
        transport: "local named pipe",
      }}
      mcpClients={[
        { clientId: "audiorouter-local", role: "editor", revoked: false, allowRecording: false },
        { clientId: "audiorouter-chatgpt", role: "operator", revoked: false, allowRecording: false },
      ]}
    />,
  );

  expect(screen.getByRole("heading", { name: "MCP connections" })).toBeTruthy();
  expect(screen.getAllByText("audiorouter-local: editor").length).toBeGreaterThan(0);
  expect(screen.getByText(/create and change saved sessions/)).toBeTruthy();
  expect(screen.getByText(/cannot receive device administration or press Play/)).toBeTruthy();
  expect(screen.getByText(/Not checked yet/)).toBeTruthy();
  expect(screen.getByRole("option", { name: "Claude Desktop (Chat)" })).toBeTruthy();
  expect(screen.getByRole("option", { name: "ChatGPT desktop (local host)" })).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "ChatGPT" }));
  expect(screen.queryByText("Connect your AI assistant")).toBeNull();
  expect(screen.getByRole("heading", { name: "ChatGPT · OpenAI tunnel" })).toBeTruthy();
  expect(screen.getByText("audiorouter-chatgpt: operator")).toBeTruthy();

  view.rerender(
    <Workbench
      {...props}
      tab="mcp"
      connected
      mcpSetupInfo={{
        cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
        cliAvailable: true,
        localVerificationAvailable: true,
        databasePath: "C:\\AudioRouter\\main.sqlite",
        pipeName: "\\\\.\\pipe\\audiorouter-control",
        transport: "local named pipe",
      }}
      mcpClients={[{ clientId: "audiorouter-local", role: "observer", revoked: true, allowRecording: false }]}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "On this PC" }));
  expect(screen.getAllByText("audiorouter-local: revoked").length).toBeGreaterThan(0);
  expect(screen.getByText(/Review Client permissions before reconnecting/)).toBeTruthy();
});

it("runs the native preflight for the exact connection name", async () => {
  const invoke = vi.fn(() => Promise.resolve());
  window.__TAURI_INTERNALS__ = { invoke } as unknown as typeof window.__TAURI_INTERNALS__;
  try {
    render(
      <Workbench
        {...props}
        tab="mcp"
        connected
        mcpSetupInfo={{
          cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
          cliAvailable: true,
          localVerificationAvailable: true,
          databasePath: "C:\\AudioRouter\\main.sqlite",
          pipeName: "\\\\.\\pipe\\audiorouter-control",
          transport: "local named pipe",
        }}
        mcpClients={[{ clientId: "audiorouter-local", role: "observer", revoked: false, allowRecording: false }]}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Check local access" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("mcp_check_local_access", { clientId: "audiorouter-local" }),
    );
    await waitFor(() => expect(screen.getByText(/A local MCP request succeeded/)).toBeTruthy());
  } finally {
    delete window.__TAURI_INTERNALS__;
  }
});

it("never turns stale or unrelated activity into a local preflight success", () => {
  render(
    <Workbench
      {...props}
      tab="mcp"
      connected
      mcpSetupInfo={{
        cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
        cliAvailable: true,
        localVerificationAvailable: true,
        databasePath: "C:\\AudioRouter\\main.sqlite",
        pipeName: "\\\\.\\pipe\\audiorouter-control",
        transport: "local named pipe",
      }}
      mcpClients={[{ clientId: "audiorouter-local", role: "observer", revoked: false, allowRecording: false }]}
      mcpActivity={[
        {
          timeUnixMs: Date.now(),
          clientId: "audiorouter-local",
          tool: "create_session",
          argumentFields: ["name"],
          outcome: "error",
          errorKind: "permissionDenied",
        },
        {
          timeUnixMs: Date.now(),
          clientId: "audiorouter-local",
          tool: "describe_capabilities",
          argumentFields: [],
          outcome: "ok",
          errorKind: null,
        },
      ]}
    />,
  );
  expect(screen.getByText(/Not checked yet/)).toBeTruthy();
  expect(screen.queryByText(/A local MCP request succeeded/)).toBeNull();
  expect(screen.getAllByText(/permissionDenied/).length).toBeGreaterThan(0);
});

const verificationProps = {
  ...props,
  tab: "mcp" as const,
  connected: true,
  mcpSetupInfo: {
    cliPath: "C:\\AudioRouter\\audiorouter-cli.exe",
    cliAvailable: true,
    localVerificationAvailable: true,
    databasePath: "C:\\AudioRouter\\main.sqlite",
    pipeName: "\\\\.\\pipe\\audiorouter-control",
    transport: "local named pipe",
  },
  mcpClients: [{ clientId: "audiorouter-local", role: "observer" as const, revoked: false, allowRecording: false }],
};

it.each([false, undefined] as const)("does not offer local checks when the shell capability is %s", (available) => {
  const invoke = vi.fn().mockResolvedValue(null);
  window.__TAURI_INTERNALS__ = { invoke };
  try {
    render(
      <Workbench
        {...verificationProps}
        mcpSetupInfo={{ ...verificationProps.mcpSetupInfo, localVerificationAvailable: available }}
      />,
    );
    for (const label of ["Check local access", "Verify assistant connection"]) {
      const button = screen.getByRole<HTMLButtonElement>("button", { name: label });
      expect(button.disabled).toBe(true);
      fireEvent.click(button);
    }
    expect(invoke).not.toHaveBeenCalled();
    expect(screen.getAllByText(available === false ? /external backend/ : /unavailable in this version/)).toHaveLength(
      2,
    );
  } finally {
    delete window.__TAURI_INTERNALS__;
  }
});

it.each(["name", "assistant", "epoch", "cliPath", "databasePath", "pipeName"] as const)(
  "discards a delayed preflight success after changing the %s",
  async (change) => {
    let finish!: () => void;
    const invoke = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    window.__TAURI_INTERNALS__ = { invoke };
    try {
      const view = render(<Workbench {...verificationProps} backendEpoch={1} />);
      fireEvent.click(screen.getByRole("button", { name: "Check local access" }));
      expect(invoke).toHaveBeenCalledWith("mcp_check_local_access", { clientId: "audiorouter-local" });
      if (change === "name") {
        fireEvent.change(screen.getByRole("textbox", { name: "Assistant client ID" }), {
          target: { value: "other-client" },
        });
        fireEvent.change(screen.getByRole("textbox", { name: "Assistant client ID" }), {
          target: { value: "audiorouter-local" },
        });
      } else if (change === "assistant") {
        fireEvent.change(screen.getByRole("combobox", { name: /assistant/i }), { target: { value: "other" } });
      } else if (change === "epoch") {
        view.rerender(<Workbench {...verificationProps} backendEpoch={2} />);
      } else {
        view.rerender(
          <Workbench
            {...verificationProps}
            backendEpoch={1}
            mcpSetupInfo={{ ...verificationProps.mcpSetupInfo, [change]: "new-value" }}
          />,
        );
      }
      await act(async () => finish());
      expect(screen.getByText(/Not checked yet/)).toBeTruthy();
      expect(screen.queryByText(/A local MCP request succeeded/)).toBeNull();
    } finally {
      delete window.__TAURI_INTERNALS__;
    }
  },
);

it("blocks Claude Code configuration and guided permissions for a name Claude would expand", () => {
  render(<Workbench {...verificationProps} />);
  fireEvent.change(screen.getByRole("combobox", { name: /assistant/i }), { target: { value: "claude-code" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Assistant client ID" }), {
    target: { value: "studio-${USERNAME}" },
  });
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Set client permissions" }).disabled).toBe(true);
  expect(screen.queryByRole("button", { name: /copy.*command/i })).toBeNull();
  expect(screen.getAllByText(/Claude Code expands that syntax/).length).toBeGreaterThan(0);
});

it("ignores a fresh same-client log entry and gives the backend's live grant precedence over stale inventory", async () => {
  vi.useFakeTimers();
  const invoke = vi
    .fn()
    .mockResolvedValueOnce({ status: "armed", attempt: "fixture" })
    .mockResolvedValueOnce({ status: "armed" })
    .mockResolvedValueOnce({ status: "revoked" });
  window.__TAURI_INTERNALS__ = { invoke };
  try {
    const view = render(<Workbench {...verificationProps} />);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Verify assistant connection" })));
    expect(invoke).toHaveBeenCalledWith("mcp_local_verification", { clientId: "audiorouter-local" });
    expect(screen.getByText(/Waiting for audiorouter-local/)).toBeTruthy();
    view.rerender(
      <Workbench
        {...verificationProps}
        mcpActivity={[
          {
            timeUnixMs: Date.now() + 1,
            clientId: "audiorouter-local",
            tool: "list_sessions",
            argumentFields: [],
            outcome: "ok",
            errorKind: null,
          },
        ]}
      />,
    );
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(invoke).toHaveBeenLastCalledWith("mcp_local_verification", {
      clientId: "audiorouter-local",
      attempt: "fixture",
    });
    expect(screen.queryByText(/fresh list_sessions request/)).toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(screen.getByText(/Authorize it again under Client permissions/)).toBeTruthy();
    expect(screen.queryByText(/fresh list_sessions request/)).toBeNull();
  } finally {
    delete window.__TAURI_INTERNALS__;
    vi.useRealTimers();
  }
});

it.each(["name", "epoch", "enrollment"] as const)(
  "discards a delayed verified reply after changing the %s",
  async (change) => {
    vi.useFakeTimers();
    let resolvePoll!: (value: unknown) => void;
    const pending = new Promise((resolve) => {
      resolvePoll = resolve;
    });
    const invoke = vi.fn().mockResolvedValueOnce({ status: "armed", attempt: "fixture" }).mockReturnValueOnce(pending);
    window.__TAURI_INTERNALS__ = { invoke };
    try {
      const view = render(
        <Workbench
          {...verificationProps}
          backendEpoch={1}
          clientsPanel={(_, invalidate) => (
            <button onClick={() => invalidate?.("audiorouter-local")}>Revoke fixture</button>
          )}
        />,
      );
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Verify assistant connection" })));
      await act(async () => vi.advanceTimersByTimeAsync(1000));
      expect(invoke).toHaveBeenCalledTimes(2);
      if (change === "name") {
        fireEvent.change(screen.getByRole("textbox", { name: "Assistant client ID" }), {
          target: { value: "my-agent" },
        });
      } else if (change === "epoch") {
        view.rerender(<Workbench {...verificationProps} backendEpoch={2} />);
      } else {
        fireEvent.click(screen.getByText("Revoke fixture"));
      }
      await act(async () => resolvePoll({ status: "verified" }));
      expect(screen.getByText(/Not verifying/)).toBeTruthy();
      expect(screen.queryByText(/fresh list_sessions request/)).toBeNull();
    } finally {
      delete window.__TAURI_INTERNALS__;
      vi.useRealTimers();
    }
  },
);
