import { useEffect, useState } from "react";
import type { McpActivity, McpSetupInfo, McpTunnelStatus, WorkbenchTab } from "./Workbench";
import { safeErrorName } from "./ErrorBoundary";
import type { UiBackend } from "./backend";

/** Shell status for the MCP and Logs tabs (moved from AppContent). */
export function useWorkbenchStatus(
  tab: WorkbenchTab,
  recordUiDiagnostic: (message: string) => void,
  backend: UiBackend,
  backendEpoch?: number,
) {
  const [mcpActivity, setMcpActivity] = useState<McpActivity[]>([]);
  const [clientInventory, setClientInventory] = useState<{
    backend: UiBackend;
    epoch: number | undefined;
    clients: Awaited<ReturnType<UiBackend["listClients"]>>;
  }>();
  const [setup, setSetup] = useState<{ backend: UiBackend; epoch: number | undefined; info: McpSetupInfo }>();
  const [mcpTunnelStatus, setMcpTunnelStatus] = useState<McpTunnelStatus | null>(null);
  const [backendActivity, setBackendActivity] = useState<Record<string, unknown>[]>([]);
  useEffect(() => {
    if ((tab !== "mcp" && tab !== "diagnostics") || !window.__TAURI_INTERNALS__?.invoke) return;
    let active = true;
    const failed = new Set<string>();
    const reportFailure = (category: string, error: unknown) => {
      if (!active || failed.has(category)) return;
      failed.add(category);
      recordUiDiagnostic(`${category} failed (${safeErrorName(error)})`);
    };
    let setupRequest = 0;
    let clientRequest = 0;
    let appliedSetupRequest = 0;
    let appliedClientRequest = 0;
    const refreshSetupInfo = () => {
      const generation = ++setupRequest;
      void window.__TAURI_INTERNALS__
        ?.invoke?.("mcp_setup_info")
        .then((info) => {
          if (active && generation > appliedSetupRequest) {
            appliedSetupRequest = generation;
            failed.delete("MCP setup read");
            setSetup({ backend, epoch: backendEpoch, info: info as McpSetupInfo });
          }
        })
        .catch((error: unknown) => reportFailure("MCP setup read", error));
    };
    const refreshTunnelStatus = () => {
      void window.__TAURI_INTERNALS__
        ?.invoke?.("mcp_tunnel_status")
        .then((status) => {
          if (active) {
            failed.delete("MCP tunnel status read");
            setMcpTunnelStatus(status as McpTunnelStatus);
          }
        })
        .catch((error: unknown) => reportFailure("MCP tunnel status read", error));
    };
    refreshTunnelStatus();
    void window.__TAURI_INTERNALS__
      .invoke("backend_diagnostics_list")
      .then((items) => {
        if (active && Array.isArray(items)) {
          failed.delete("Backend activity read");
          setBackendActivity(items as Record<string, unknown>[]);
        }
      })
      .catch((error: unknown) => reportFailure("Backend activity read", error));
    const refreshActivity = () => {
      void window.__TAURI_INTERNALS__
        ?.invoke?.("mcp_activity_list")
        .then((items) => {
          if (active && Array.isArray(items)) {
            failed.delete("MCP activity read");
            setMcpActivity(items as McpActivity[]);
          }
        })
        .catch((error: unknown) => reportFailure("MCP activity read", error));
      refreshTunnelStatus();
      refreshSetupInfo();
      void window.__TAURI_INTERNALS__
        ?.invoke?.("backend_diagnostics_list")
        .then((items) => {
          if (active && Array.isArray(items)) {
            failed.delete("Backend activity read");
            setBackendActivity(items as Record<string, unknown>[]);
          }
        })
        .catch((error: unknown) => reportFailure("Backend activity read", error));
      const generation = ++clientRequest;
      void backend
        .listClients({ includeEnrollmentVersion: true })
        .then((items) => {
          if (active && generation > appliedClientRequest) {
            appliedClientRequest = generation;
            failed.delete("MCP client permissions read");
            setClientInventory({ backend, epoch: backendEpoch, clients: items });
          }
        })
        .catch((error: unknown) => reportFailure("MCP client permissions read", error));
    };
    refreshActivity();
    const timer = window.setInterval(refreshActivity, 2000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [tab, recordUiDiagnostic, backend, backendEpoch]);
  const mcpClients =
    clientInventory?.backend === backend && clientInventory.epoch === backendEpoch ? clientInventory.clients : [];
  const mcpSetupInfo = setup?.backend === backend && setup.epoch === backendEpoch ? setup.info : null;
  return { mcpActivity, mcpClients, mcpSetupInfo, mcpTunnelStatus, backendActivity };
}
