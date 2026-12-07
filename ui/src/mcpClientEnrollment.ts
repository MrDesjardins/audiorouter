import type { UiBackend } from "./backend";
import { uiIdempotencyKey } from "./idempotency";

/** The setup action may enroll an Observer, but never overwrite a newer grant. */
export async function ensureMcpObserver(
  backend: Pick<UiBackend, "listClients" | "authorizeClient">,
  clientId: string,
  unavailable: string,
) {
  const clients = await backend.listClients({ includeEnrollmentVersion: true });
  const current = clients.find((client) => client.clientId === clientId);
  if (current && !current.revoked) return;
  const expected = current ? current.enrollmentVersion : null;
  if (expected === undefined || (current && !expected)) throw new Error(unavailable);
  await backend.authorizeClient(clientId, "observer", uiIdempotencyKey(`authorize-${clientId}`), false, expected);
}
