"use client"

import { useMemo, useState } from "react"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Chart } from "@/components/ui/aurora/chart"
import { type Column, DataTable } from "@/components/ui/aurora/data-table"
import {
  type CostBasis,
  type ProviderUsageOverview,
  type UsageSummary,
  formatCost,
  formatCount,
  formatOptionalCost,
  totalTokens,
} from "../../lib/usage/api"
import { Toggle } from "../observatory/shared"

const COST_BASIS_TONE: Record<string, BadgeTone> = {
  reported: "success",
  estimated: "cyan",
  partial_estimate: "warn",
  unknown: "neutral",
}

const COST_BASIS_LABEL: Record<string, string> = {
  reported: "Reported",
  estimated: "Estimated",
  partial_estimate: "Partial est.",
  unknown: "Unknown",
}

function buildEffectiveProviders(data: UsageSummary): ProviderUsageOverview[] {
  if (data.providers && data.providers.length > 0) return data.providers
  const list: ProviderUsageOverview[] = [
    {
      provider: "claude",
      label: "Claude Code",
      has_data: data.by_day.length > 0,
      input_tokens: data.totals.input_tokens,
      output_tokens: data.totals.output_tokens,
      cache_read_tokens: data.totals.cache_read_tokens,
      cache_creation_tokens: data.totals.cache_creation_tokens,
      requests: null,
      sessions: data.totals.sessions,
      cost_usd: data.by_day.length > 0 ? data.totals.cost_usd : null,
      cost_basis: data.by_day.length > 0 ? "reported" : "unknown",
      by_day: data.by_day.map((g) => ({
        ...g,
        requests: null,
        cost_basis: "reported",
      })),
      by_model: data.by_model.map((g) => ({
        ...g,
        requests: null,
        cost_basis: "reported",
      })),
      by_host: (data.by_host ?? []).map((g) => ({
        ...g,
        requests: null,
        cost_basis: "reported",
      })),
      by_host_model: (data.by_host_model ?? []).map((g) => ({
        ...g,
        requests: null,
        cost_basis: "reported",
      })),
    },
  ]
  if (data.antigravity) {
    const agy = data.antigravity
    list.push({
      provider: "antigravity",
      label: "Antigravity",
      has_data: agy.by_day.length > 0,
      input_tokens: agy.totals.input_tokens,
      output_tokens: agy.totals.output_tokens,
      cache_read_tokens: agy.totals.cache_read_tokens,
      cache_creation_tokens: 0,
      requests: agy.totals.requests,
      sessions: agy.totals.sessions,
      cost_usd: null,
      cost_basis: "unknown",
      by_day: agy.by_day.map((g) => ({
        ...g,
        cache_creation_tokens: 0,
        cost_usd: null,
        cost_basis: "unknown",
      })),
      by_model: agy.by_model.map((g) => ({
        ...g,
        cache_creation_tokens: 0,
        cost_usd: null,
        cost_basis: "unknown",
      })),
      by_host: (agy.by_host ?? []).map((g) => ({
        ...g,
        cache_creation_tokens: 0,
        cost_usd: null,
        cost_basis: "unknown",
      })),
      by_host_model: (agy.by_host_model ?? []).map((g) => ({
        ...g,
        cache_creation_tokens: 0,
        cost_usd: null,
        cost_basis: "unknown",
      })),
    })
  }
  return list
}

export function UsageOverview({ data }: { data: UsageSummary }) {
  const [trendMetric, setTrendMetric] = useState<"tokens" | "cost">("tokens")
  const { providers, activeProviders, dailyTrend, hostModelRows } = useMemo(() => {
    const list = buildEffectiveProviders(data)
    const active = list.filter((p) => p.has_data)

    const byDay = new Map<string, { tokens: number; cost: number }>()
    for (const provider of list) {
      for (const day of provider.by_day) {
        const current = byDay.get(day.name) ?? { tokens: 0, cost: 0 }
        current.tokens += totalTokens(day)
        current.cost += day.cost_usd ?? 0
        byDay.set(day.name, current)
      }
    }
    const trend = [...byDay.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([day, stats]) => ({
        label: day.slice(5),
        tokens: stats.tokens,
        cost: Number(stats.cost.toFixed(2)),
      }))

    const rows: Array<{
      provider: string
      host: string
      model: string
      sessions: string
      tokens: string
      input: string
      output: string
      cost: string
      rawTokens: number
    }> = []
    for (const provider of active) {
      for (const item of provider.by_host_model) {
        const t = totalTokens(item)
        rows.push({
          provider: provider.label,
          host: item.host,
          model: item.model,
          sessions: formatCount(item.sessions),
          tokens: formatCount(t),
          input: formatCount(item.input_tokens),
          output: formatCount(item.output_tokens),
          cost: formatOptionalCost(item.cost_usd, item.cost_basis),
          rawTokens: t,
        })
      }
    }
    rows.sort((a, b) => b.rawTokens - a.rawTokens)

    return {
      providers: list,
      activeProviders: active,
      dailyTrend: trend,
      hostModelRows: rows,
    }
  }, [data])

  const combinedTokens = activeProviders.reduce((sum, p) => sum + totalTokens(p), 0)
  const combinedSessions = activeProviders.reduce((sum, p) => sum + p.sessions, 0)
  const knownCosts = activeProviders.filter((p) => p.cost_usd !== null)
  const combinedKnownCost = knownCosts.reduce((sum, p) => sum + (p.cost_usd ?? 0), 0)
  const hasEstimatedOnly = activeProviders.some(
    (p) => p.cost_basis === "estimated" || p.cost_basis === "partial_estimate",
  )
  const hasUnknownCost = activeProviders.some((p) => p.cost_usd === null)

  if (activeProviders.length === 0) {
    return null
  }

  return (
    <section className="grid gap-4" aria-labelledby="usage-overview-heading">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 id="usage-overview-heading" className="m-0 text-lg font-bold">
            Provider comparison &amp; trends
          </h2>
          <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
            Combined usage across all reporting providers. Costs are reported directly by Claude
            Code or estimated from list pricing where known; unknown models are never counted as
            zero.
          </p>
        </div>
      </div>

      <dl className="m-0 grid grid-cols-2 gap-3 lg:grid-cols-4">
        <div className="aurora-surface p-4 grid gap-1">
          <dt className="aurora-meta-label">Active providers</dt>
          <dd className="m-0 text-xl font-bold">
            {activeProviders.length} / {providers.length}
          </dd>
        </div>
        <div className="aurora-surface p-4 grid gap-1">
          <dt className="aurora-meta-label">Total tokens</dt>
          <dd className="m-0 text-xl font-bold">{formatCount(combinedTokens)}</dd>
        </div>
        <div className="aurora-surface p-4 grid gap-1">
          <dt className="aurora-meta-label">Total sessions</dt>
          <dd className="m-0 text-xl font-bold">{formatCount(combinedSessions)}</dd>
        </div>
        <div className="aurora-surface p-4 grid gap-1">
          <dt className="aurora-meta-label">Known / estimated cost</dt>
          <dd className="m-0 text-xl font-bold">
            {knownCosts.length > 0
              ? `${hasEstimatedOnly ? "~" : ""}${formatCost(combinedKnownCost)}${hasUnknownCost ? "+" : ""}`
              : "Unknown"}
          </dd>
        </div>
      </dl>

      <DataTable
        aria-label="Provider comparison"
        data={providers.map((provider) => {
          const tokens = totalTokens(provider)
          return {
            label: provider.label,
            status: provider.has_data ? "Reporting" : "No data",
            sessions: provider.has_data ? formatCount(provider.sessions) : "—",
            input: provider.has_data ? formatCount(provider.input_tokens) : "—",
            output: provider.has_data ? formatCount(provider.output_tokens) : "—",
            cacheRead: provider.has_data ? formatCount(provider.cache_read_tokens) : "—",
            share:
              combinedTokens > 0 && provider.has_data
                ? `${((tokens / combinedTokens) * 100).toFixed(1)}%`
                : "—",
            raw: provider,
          }
        })}
        columns={
          [
            { key: "label", label: "Provider", sortable: true },
            {
              key: "status",
              label: "Status",
              render: (_v, row) => {
                const provider = row.raw as ProviderUsageOverview
                return (
                  <Badge tone={provider.has_data ? "success" : "neutral"}>
                    {provider.has_data ? "Reporting" : "No data"}
                  </Badge>
                )
              },
            },
            { key: "sessions", label: "Sessions" },
            { key: "input", label: "Input" },
            { key: "output", label: "Output" },
            { key: "cacheRead", label: "Cache read" },
            { key: "share", label: "Share" },
            {
              key: "cost",
              label: "Cost",
              render: (_v, row) => {
                const provider = row.raw as ProviderUsageOverview
                return (
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="aurora-mono">
                      {formatOptionalCost(provider.cost_usd, provider.cost_basis)}
                    </span>
                    {provider.has_data && <CostBasisBadge basis={provider.cost_basis} />}
                  </div>
                )
              },
            },
          ] as Column<Record<string, unknown>>[]
        }
      />

      {dailyTrend.length > 0 && (
        <section className="grid gap-2" aria-label="Daily usage trend">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="aurora-text-eyebrow m-0">Daily trend (UTC)</h3>
            <div className="flex items-center gap-2" role="group" aria-label="Trend metric">
              <Toggle
                pressed={trendMetric === "tokens"}
                onToggle={() => setTrendMetric("tokens")}
              >
                Tokens / day
              </Toggle>
              <Toggle pressed={trendMetric === "cost"} onToggle={() => setTrendMetric("cost")}>
                Reported cost / day ($)
              </Toggle>
            </div>
          </div>
          <Chart
            type="line"
            ariaLabel={
              trendMetric === "tokens"
                ? "Daily total tokens trend across providers"
                : "Daily reported cost trend in USD"
            }
            data={dailyTrend.map((point) => ({
              label: point.label,
              value: trendMetric === "tokens" ? point.tokens : point.cost,
            }))}
          />
        </section>
      )}

      {hostModelRows.length > 0 && (
        <section className="grid gap-2" aria-label="Breakdown by host and model">
          <h3 className="aurora-text-eyebrow m-0">Breakdown by host and model</h3>
          <DataTable
            data={hostModelRows}
            columns={[
              { key: "host", label: "Host", sortable: true },
              { key: "provider", label: "Provider", sortable: true },
              { key: "model", label: "Model", sortable: true },
              { key: "sessions", label: "Sessions" },
              { key: "input", label: "Input" },
              { key: "output", label: "Output" },
              { key: "cost", label: "Cost / Est." },
            ]}
          />
        </section>
      )}
    </section>
  )
}

export function CostBasisBadge({ basis }: { basis: CostBasis }) {
  return (
    <Badge tone={COST_BASIS_TONE[basis] ?? "neutral"}>
      {COST_BASIS_LABEL[basis] ?? basis}
    </Badge>
  )
}
