// Typed client for the error-signature REST routes.

export const ERROR_LIST_LIMIT = 200
export const MAX_NOTES_CHARS = 4096

export const SNOOZE_PRESETS = [
  { label: "Snooze 1h", minutes: 60 },
  { label: "Snooze 6h", minutes: 360 },
  { label: "Snooze 24h", minutes: 1440 },
  { label: "Snooze 7d", minutes: 10080 },
] as const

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
  snoozed_until?: string | null
}

export interface ErrorSignatureList {
  signatures: ErrorSignature[]
  filtered_count: number
  candidate_rows: number
  candidate_cap: number
  candidate_window_truncated: boolean
}

export interface ErrorSignatureGroup {
  key: string
  template: string
  severity: string
  totalCount: number
  countLast1h: number
  firstSeenAt: string
  lastSeenAt: string
  hosts: string[]
  signatures: ErrorSignature[]
}

export interface AckPatternResult {
  matched_count: number
  matched_hashes: string[]
  acknowledged_at: string | null
  snoozed_until: string | null
  actor: string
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

export interface AckPatternInput {
  pattern?: string
  signatureHashes?: string[]
  snoozeMinutes?: number
  note?: string
}

/** Pattern-based acknowledgement or snoozing (admin route). */
export function ackOrSnoozePattern(
  token: string,
  adminToken: string,
  input: AckPatternInput,
  signal?: AbortSignal,
): Promise<AckPatternResult> {
  const payload: Record<string, unknown> = {}
  const pattern = input.pattern?.trim()
  if (pattern) payload.pattern = pattern
  if (input.signatureHashes && input.signatureHashes.length > 0) {
    payload.signature_hashes = input.signatureHashes
  }
  if (typeof input.snoozeMinutes === "number" && input.snoozeMinutes > 0) {
    payload.snooze_minutes = input.snoozeMinutes
  }
  const note = input.note?.trim()
  if (note) payload.notes = note

  return request<AckPatternResult>("/api/errors/ack-pattern", {
    method: "POST",
    headers: {
      Authorization: `Bearer ${token}`,
      "Content-Type": "application/json",
      "X-Cortex-Admin-Token": adminToken,
    },
    body: JSON.stringify(payload),
    signal,
  })
}

const SEVERITY_ORDER: Record<string, number> = {
  emerg: 0,
  alert: 1,
  crit: 2,
  err: 3,
  warning: 4,
  notice: 5,
  info: 6,
  debug: 7,
}

/** Normalize template text so repeats differing only by numbers/UUIDs/IPs/whitespace group together. */
export function normalizeErrorGroupKey(template: string): string {
  return template
    .trim()
    .toLowerCase()
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b/g, "<ip>")
    .replace(/\b0x[0-9a-f]+\b/g, "<hex>")
    .replace(/\b\d+\b/g, "<n>")
    .replace(/\s+/g, " ")
}

export function groupErrorSignatures(signatures: ErrorSignature[]): ErrorSignatureGroup[] {
  const map = new Map<string, ErrorSignatureGroup>()
  for (const sig of signatures) {
    const key = normalizeErrorGroupKey(sig.template)
    const existing = map.get(key)
    if (!existing) {
      map.set(key, {
        key,
        template: sig.template,
        severity: sig.severity,
        totalCount: sig.total_count,
        countLast1h: sig.count_last_1h,
        firstSeenAt: sig.first_seen_at,
        lastSeenAt: sig.last_seen_at,
        hosts: sig.sample_hostname ? [sig.sample_hostname] : [],
        signatures: [sig],
      })
    } else {
      existing.signatures.push(sig)
      existing.totalCount += sig.total_count
      existing.countLast1h += sig.count_last_1h
      if (sig.first_seen_at < existing.firstSeenAt) existing.firstSeenAt = sig.first_seen_at
      if (sig.last_seen_at > existing.lastSeenAt) existing.lastSeenAt = sig.last_seen_at
      if (
        (SEVERITY_ORDER[sig.severity] ?? 99) < (SEVERITY_ORDER[existing.severity] ?? 99)
      ) {
        existing.severity = sig.severity
      }
      if (sig.sample_hostname && !existing.hosts.includes(sig.sample_hostname)) {
        existing.hosts.push(sig.sample_hostname)
      }
    }
  }
  return [...map.values()].sort((a, b) => b.lastSeenAt.localeCompare(a.lastSeenAt))
}

/** Build an Investigate link targeting the host's surrounding logs (+/- 15 minutes around last_seen_at). */
export function buildInvestigateLogsHref(signature: ErrorSignature, windowMinutes = 15): string {
  const params = new URLSearchParams()
  if (signature.sample_hostname) params.set("host", signature.sample_hostname)
  const centerMs = Date.parse(signature.last_seen_at)
  if (Number.isFinite(centerMs)) {
    const deltaMs = windowMinutes * 60 * 1000
    params.set("since", new Date(centerMs - deltaMs).toISOString())
    params.set("until", new Date(centerMs + deltaMs).toISOString())
  } else {
    params.set("since", "1h")
  }
  params.set("q", `Why is ${signature.sample_hostname || "this host"} logging: ${signature.template.slice(0, 120)}`)
  return `/investigate/?${params.toString()}`
}
