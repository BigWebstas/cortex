// Typed client for the usage REST route (multi-provider totals, trends, host/model, cost estimates).

export const USAGE_RANGES = [1, 7, 30] as const
export type UsageRange = (typeof USAGE_RANGES)[number]

export type CostBasis = "reported" | "estimated" | "partial_estimate" | "unknown" | string

export interface UsageTotals {
  cost_usd: number
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  sessions: number
}

export interface UsageGroup extends UsageTotals {
  /** A UTC day (`YYYY-MM-DD`), model name, or hostname. */
  name: string
}

export interface HostModelUsageGroup extends UsageTotals {
  host: string
  model: string
}

/** Token counts only: transcript-derived usage before optional pricing estimates. */
export interface TokenTotals {
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  /** Model calls that reported usage. */
  requests: number
  sessions: number
}

export interface TokenGroup extends TokenTotals {
  /** A UTC day (`YYYY-MM-DD`), model name, or hostname. */
  name: string
}

export interface HostModelTokenGroup extends TokenTotals {
  host: string
  model: string
}

export interface TokenUsage {
  totals: TokenTotals
  by_day: TokenGroup[]
  by_model: TokenGroup[]
  models_truncated: boolean
  by_host?: TokenGroup[]
  by_host_model?: HostModelTokenGroup[]
}

export interface ProviderUsageRow {
  name: string
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  requests: number | null
  sessions: number
  cost_usd: number | null
  cost_basis: CostBasis
}

export interface ProviderHostModelRow {
  host: string
  model: string
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  requests: number | null
  sessions: number
  cost_usd: number | null
  cost_basis: CostBasis
}

export interface ProviderUsageOverview {
  provider: string
  label: string
  has_data: boolean
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens: number
  requests: number | null
  sessions: number
  cost_usd: number | null
  cost_basis: CostBasis
  by_day: ProviderUsageRow[]
  by_model: ProviderUsageRow[]
  by_host: ProviderUsageRow[]
  by_host_model: ProviderHostModelRow[]
}

export interface UsageSummary {
  since: string
  until: string
  days: number
  totals: UsageTotals
  by_day: UsageGroup[]
  by_model: UsageGroup[]
  models_truncated: boolean
  by_host?: UsageGroup[]
  by_host_model?: HostModelUsageGroup[]
  /** Absent when the server predates Antigravity usage. */
  antigravity?: TokenUsage
  /** Present on servers with cross-provider overview + pricing estimates. */
  providers?: ProviderUsageOverview[]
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

export function formatOptionalCost(value: number | null | undefined, basis?: CostBasis): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "Unknown"
  const formatted = formatCost(value)
  if (basis === "estimated") return `~${formatted}`
  if (basis === "partial_estimate") return `~${formatted} (partial)`
  return formatted
}

export function totalTokens(row: {
  input_tokens: number
  output_tokens: number
  cache_read_tokens: number
  cache_creation_tokens?: number
}): number {
  return (
    row.input_tokens +
    row.output_tokens +
    row.cache_read_tokens +
    (row.cache_creation_tokens ?? 0)
  )
}
