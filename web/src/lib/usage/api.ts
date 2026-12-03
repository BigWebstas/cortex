// Typed client for the usage REST route (Claude Code and Antigravity).

export const USAGE_RANGES = [1, 7, 30] as const
export type UsageRange = (typeof USAGE_RANGES)[number]

export interface UsageTotals {
  cost_usd: number
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  sessions: number
}

export interface UsageGroup extends UsageTotals {
  /** A UTC day (`YYYY-MM-DD`) or a model name. */
  name: string
}

/** Token counts only: Antigravity reports no cost. */
export interface TokenTotals {
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  /** Model calls that reported usage. */
  requests: number
  sessions: number
}

export interface TokenGroup extends TokenTotals {
  /** A UTC day (`YYYY-MM-DD`) or a model name. */
  name: string
}

export interface TokenUsage {
  totals: TokenTotals
  by_day: TokenGroup[]
  by_model: TokenGroup[]
  models_truncated: boolean
}

export interface UsageSummary {
  since: string
  until: string
  days: number
  totals: UsageTotals
  by_day: UsageGroup[]
  by_model: UsageGroup[]
  models_truncated: boolean
  /** Absent when the server predates Antigravity usage. */
  antigravity?: TokenUsage
}

export class UsageApiError extends Error {
  constructor(
    readonly status: number,
    detail: string,
  ) {
    super(detail ? `${status}: ${detail}` : `Request failed with status ${status}`)
    this.name = "UsageApiError"
  }
}

export async function getUsage(
  token: string,
  days: UsageRange,
  signal?: AbortSignal,
): Promise<UsageSummary> {
  const response = await fetch(`/api/usage?days=${days}`, {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
    signal,
  })
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null)
    const detail = (body as { error?: unknown } | null)?.error
    throw new UsageApiError(response.status, typeof detail === "string" ? detail.slice(0, 240) : "")
  }
  return (await response.json()) as UsageSummary
}

const COUNT = new Intl.NumberFormat("en-US")
const COST = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
})

export function formatCount(value: number): string {
  return COUNT.format(value)
}

/** Small nonzero costs must not read as zero. */
export function formatCost(value: number): string {
  return value > 0 && value < 0.01 ? "< $0.01" : COST.format(value)
}
