import { expect, it, vi } from "vitest";
import { ensureMcpObserver } from "./mcpClientEnrollment";

const clientId = "audiorouter-chatgpt";

it("does not retry or overwrite a grant changed after setup read it", async () => {
  const conflict = new Error("enrollment changed");
  const backend = {
    listClients: vi.fn().mockResolvedValue([{ clientId, role: "operator", revoked: true, enrollmentVersion: "v1" }]),
    authorizeClient: vi.fn().mockRejectedValue(conflict),
  };
  await expect(ensureMcpObserver(backend, clientId, "unavailable")).rejects.toBe(conflict);
  expect(backend.listClients).toHaveBeenCalledWith({ includeEnrollmentVersion: true });
  expect(backend.authorizeClient).toHaveBeenCalledExactlyOnceWith(
    clientId,
    "observer",
    expect.any(String),
    false,
    "v1",
  );
});

it("keeps an existing active grant and never renews a versionless revoked grant", async () => {
  const backend = {
    listClients: vi.fn().mockResolvedValue([{ clientId, role: "operator", revoked: false }]),
    authorizeClient: vi.fn(),
  };
  await expect(ensureMcpObserver(backend, clientId, "unavailable")).resolves.toBeUndefined();
  backend.listClients.mockResolvedValue([{ clientId, role: "operator", revoked: true }]);
  await expect(ensureMcpObserver(backend, clientId, "unavailable")).rejects.toThrow("unavailable");
  expect(backend.authorizeClient).not.toHaveBeenCalled();
});
