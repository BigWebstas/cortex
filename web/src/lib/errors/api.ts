// Typed client for the error-signature REST routes.

export const ERROR_LIST_LIMIT = 200
export const MAX_NOTES_CHARS = 4096

export interface ErrorSignature {
  signature_hash: string
  template: string
  sample_message: string
  severity: string
  sample_hostname: string
  sample_app_name: string | null
  first_seen_at: string
  last_seen_at: string
  total_count: number
  count_last_1h: number
  acknowledged_at: string | null
}

export interface ErrorSignatureList {
  signatures: ErrorSignature[]
  filtered_count: number
  candidate_rows: number
  candidate_cap: number
  candidate_window_truncated: boolean
}

export class ErrorsApiError extends Error {
  constructor(
    readonly status: number,
    detail: string,
  ) {
    super(detail ? `${status}: ${detail}` : `Request failed with status ${status}`)
    this.name = "ErrorsApiError"
  }
}

async function request<T>(path: string, init: RequestInit): Promise<T> {
  const response = await fetch(path, { ...init, cache: "no-store" })
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null)
    const detail = (body as { error?: unknown } | null)?.error
    throw new ErrorsApiError(response.status, typeof detail === "string" ? detail.slice(0, 240) : "")
  }
  return (await response.json()) as T
}

export function listErrorSignatures(
  token: string,
  includeAcknowledged: boolean,
  signal?: AbortSignal,
): Promise<ErrorSignatureList> {
  const params = new URLSearchParams({ limit: String(ERROR_LIST_LIMIT) })
  if (includeAcknowledged) params.set("include_acknowledged", "true")
  return request<ErrorSignatureList>(`/api/errors/unaddressed?${params.toString()}`, {
    headers: { Authorization: `Bearer ${token}` },
    signal,
  })
}

export interface AckChange {
  signatureHash: string
  action: "ack" | "unack"
  note?: string
}

/** Ack and unack are admin routes: both tokens are required. */
export async function changeAcknowledgement(
  token: string,
  adminToken: string,
  { signatureHash, action, note }: AckChange,
  signal?: AbortSignal,
): Promise<void> {
  const text = note?.trim()
  await request<unknown>(`/api/errors/${action}`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${token}`,
      "Content-Type": "application/json",
      "X-Cortex-Admin-Token": adminToken,
    },
    body: JSON.stringify({
      signature_hash: signatureHash,
      ...(text ? { [action === "ack" ? "notes" : "reason"]: text } : {}),
    }),
    signal,
  })
}
