"use client"

import { type FormEvent, useEffect, useState } from "react"

import { Banner } from "@/components/ui/aurora/banner"
import { Button } from "@/components/ui/aurora/button"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { Chart } from "@/components/ui/aurora/chart"
import { DataTable } from "@/components/ui/aurora/data-table"
import { Input } from "@/components/ui/aurora/input"
import { AuthProvider, useAuth } from "../../lib/observatory/auth-context"
import {
  type ProviderUsageOverview,
  type TokenGroup,
  type TokenUsage,
  USAGE_RANGES,
  UsageApiError,
  type UsageGroup,
  type UsageRange,
  type UsageSummary,
  formatCost,
  formatCount,
  formatOptionalCost,
  getUsage,
  totalTokens,
} from "../../lib/usage/api"
import { LoadError, Toggle } from "../observatory/shared"
import { TokenUsername } from "../token-username"
import { UsageOverview } from "./usage-overview"

const RANGE_LABELS: Record<UsageRange, string> = { 1: "24 hours", 7: "7 days", 30: "30 days" }

export function UsageWorkspace() {
  return (
    <AuthProvider>
      <UsageSession />
    </AuthProvider>
  )
}

function UsageSession() {
  const { session, snapshot } = useAuth()
  const connected = snapshot.status === "connected"

  const handleConnect = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const form = event.currentTarget
    const token = new FormData(form).get("token")
    // Empty the field so the token does not stay in the page.
    form.reset()
    session.connect(typeof token === "string" ? token : "")
  }

  return (
    <>
      {snapshot.status === "unauthorized" && (
        <Banner
          variant="error"
          description="Token rejected. The token was cleared. Enter a valid CORTEX_API_TOKEN to reconnect."
        />
      )}
      <Card>
        <CardContent className="p-5">
          {connected ? (
            <Button type="button" onClick={() => session.clear()}>
              Clear token
            </Button>
          ) : (
            <form className="flex flex-col gap-2 sm:flex-row sm:items-end" onSubmit={handleConnect}>
              <TokenUsername />
              <label className="grid gap-1 text-sm" htmlFor="usage-token">
                Bearer token
                <Input id="usage-token" name="token" type="password" autoComplete="current-password" />
              </label>
              <Button type="submit" variant="aurora">
                Connect
              </Button>
            </form>
          )}
        </CardContent>
      </Card>
      {/* Remounting per epoch drops loaded totals with the session. */}
      {connected && <Usage key={snapshot.epoch} />}
    </>
  )
}

function Usage() {
  const { session, snapshot } = useAuth()
  const { epoch, signal } = snapshot
  const [days, setDays] = useState<UsageRange>(7)
  const [revision, setRevision] = useState(0)
  const [result, setResult] = useState<{ key: string; data?: UsageSummary; error?: string } | null>(null)
  const key = `${days}:${revision}`

  useEffect(() => {
    const token = session.getToken()
    if (!token) return
    const controller = new AbortController()
    const abort = () => controller.abort()
    signal.addEventListener("abort", abort)
    getUsage(token, days, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) setResult({ key, data })
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return
        if (error instanceof UsageApiError && (error.status === 401 || error.status === 403)) {
          session.unauthorized(epoch)
        } else {
          setResult({ key, error: error instanceof Error ? error.message : "Request failed" })
        }
      })
    return () => {
      signal.removeEventListener("abort", abort)
      controller.abort()
    }
  }, [session, epoch, signal, days, key])

  const refresh = () => setRevision((value) => value + 1)
  // A result for another range or revision is stale and must not be shown.
  const current = result?.key === key ? result : null

  return (
    <>
      <div className="flex flex-wrap items-center gap-2" role="group" aria-label="Time range">
        {USAGE_RANGES.map((range) => (
          <Toggle key={range} pressed={days === range} onToggle={() => setDays(range)}>
            {RANGE_LABELS[range]}
          </Toggle>
        ))}
        <Button type="button" size="sm" onClick={refresh}>
          Refresh
        </Button>
      </div>
      {!current && (
        <p className="m-0 text-sm" role="status">
          Loading usage…
        </p>
      )}
      {current?.error && <LoadError message={current.error} onRetry={refresh} />}
      {current?.data && <Summary data={current.data} />}
    </>
  )
}

function Summary({ data }: { data: UsageSummary }) {
  const agyOverview = data.providers?.find((p) => p.provider === "antigravity")
  const extraProviders = (data.providers ?? []).filter(
    (p) => p.provider !== "claude" && p.provider !== "antigravity" && p.has_data,
  )

  return (
    <div className="grid gap-6">
      <UsageOverview data={data} />

      <section className="grid gap-3" aria-labelledby="usage-claude">
        <h2 id="usage-claude" className="m-0 text-lg font-bold">
          Claude Code
        </h2>
        <ClaudeSummary data={data} />
      </section>

      {data.antigravity && (
        <section className="grid gap-3" aria-labelledby="usage-antigravity">
          <h2 id="usage-antigravity" className="m-0 text-lg font-bold">
            Antigravity
          </h2>
          <AntigravitySummary data={data.antigravity} overview={agyOverview} />
        </section>
      )}

      {extraProviders.map((provider) => (
        <section
          key={provider.provider}
          className="grid gap-3"
          aria-labelledby={`usage-${provider.provider}`}
        >
          <h2 id={`usage-${provider.provider}`} className="m-0 text-lg font-bold">
            {provider.label}
          </h2>
          <ExtraProviderSummary provider={provider} />
        </section>
      ))}
    </div>
  )
}

function Empty({ children }: { children: string }) {
  return (
    <Card>
      <CardContent className="p-5">
        <p className="m-0 text-sm">{children}</p>
      </CardContent>
    </Card>
  )
}

function Stats({ stats }: { stats: string[][] }) {
  return (
    <dl className="m-0 grid grid-cols-2 gap-3 lg:grid-cols-3">
      {stats.map(([label, value]) => (
        <div key={label} className="aurora-surface p-4 grid gap-1">
          <dt className="aurora-meta-label">{label}</dt>
          <dd className="m-0 text-xl font-bold break-words">{value}</dd>
        </div>
      ))}
    </dl>
  )
}

function AntigravitySummary({
  data,
  overview,
}: {
  data: TokenUsage
  overview?: ProviderUsageOverview
}) {
  if (data.by_day.length === 0) {
    return (
      <Empty>
        No Antigravity usage in this range. Run the Cortex agent with transcript forwarding on a
        machine that uses Antigravity.
      </Empty>
    )
  }
  const { totals } = data
  const costByModel = new Map(
    (overview?.by_model ?? []).map((row) => [
      row.name,
      formatOptionalCost(row.cost_usd, row.cost_basis),
    ]),
  )
  const costByHost = new Map(
    (overview?.by_host ?? []).map((row) => [
      row.name,
      formatOptionalCost(row.cost_usd, row.cost_basis),
    ]),
  )
  const stats: string[][] = [
    ["Model calls", formatCount(totals.requests)],
    ["Sessions", formatCount(totals.sessions)],
    ["Input tokens", formatCount(totals.input_tokens)],
    ["Output tokens", formatCount(totals.output_tokens)],
    ["Cache read tokens", formatCount(totals.cache_read_tokens)],
    [
      "Estimated cost (known pricing)",
      formatOptionalCost(overview?.cost_usd, overview?.cost_basis),
    ],
  ]
  const trendData = [...data.by_day]
    .reverse()
    .map((day) => ({ label: day.name.slice(5), value: totalTokens(day) }))

  return (
    <>
      <Stats stats={stats} />
      {trendData.length > 1 && (
        <Chart
          type="line"
          ariaLabel="Antigravity daily token trend"
          data={trendData}
        />
      )}
      <TokenBreakdown
        title="Antigravity by model"
        column="Model"
        groups={data.by_model}
        costs={costByModel}
      />
      {data.models_truncated && (
        <Banner
          variant="warn"
          description="Only the models with the most tokens are listed. Totals include all of them."
        />
      )}
      {data.by_host && data.by_host.length > 0 && (
        <TokenBreakdown
          title="Antigravity by host"
          column="Host"
          groups={data.by_host}
          costs={costByHost}
        />
      )}
      <TokenBreakdown title="Antigravity by day (UTC)" column="Day" groups={data.by_day} />
    </>
  )
}

function ExtraProviderSummary({ provider }: { provider: ProviderUsageOverview }) {
  return (
    <>
      <Stats
        stats={[
          ["Estimated cost", formatOptionalCost(provider.cost_usd, provider.cost_basis)],
          ["Sessions", formatCount(provider.sessions)],
          ["Input tokens", formatCount(provider.input_tokens)],
          ["Output tokens", formatCount(provider.output_tokens)],
          ["Cache read tokens", formatCount(provider.cache_read_tokens)],
        ]}
      />
      {provider.by_model.length > 0 && (
        <section className="grid gap-2" aria-label={`${provider.label} by model`}>
          <h3 className="aurora-text-eyebrow m-0">{provider.label} by model</h3>
          <DataTable
            data={provider.by_model.map((row) => ({
              name: row.name,
              cost: formatOptionalCost(row.cost_usd, row.cost_basis),
              sessions: formatCount(row.sessions),
              input: formatCount(row.input_tokens),
              output: formatCount(row.output_tokens),
              cacheRead: formatCount(row.cache_read_tokens),
            }))}
            columns={[
              { key: "name", label: "Model", sortable: true },
              { key: "cost", label: "Est. cost" },
              { key: "sessions", label: "Sessions" },
              { key: "input", label: "Input" },
              { key: "output", label: "Output" },
              { key: "cacheRead", label: "Cache read" },
            ]}
          />
        </section>
      )}
    </>
  )
}

function TokenBreakdown({
  title,
  column,
  groups,
  costs,
}: {
  title: string
  column: string
  groups: TokenGroup[]
  costs?: Map<string, string>
}) {
  return (
    <section className="grid gap-2" aria-label={title}>
      <h3 className="aurora-text-eyebrow m-0">{title}</h3>
      <DataTable
        data={groups.map((group) => ({
          name: group.name,
          calls: formatCount(group.requests),
          sessions: formatCount(group.sessions),
          input: formatCount(group.input_tokens),
          output: formatCount(group.output_tokens),
          cacheRead: formatCount(group.cache_read_tokens),
          ...(costs ? { estCost: costs.get(group.name) ?? "Unknown" } : {}),
        }))}
        columns={[
          { key: "name", label: column, sortable: true },
          ...(costs ? [{ key: "estCost", label: "Est. cost" }] : []),
          { key: "calls", label: "Calls" },
          { key: "sessions", label: "Sessions" },
          { key: "input", label: "Input" },
          { key: "output", label: "Output" },
          { key: "cacheRead", label: "Cache read" },
        ]}
      />
    </section>
  )
}

function ClaudeSummary({ data }: { data: UsageSummary }) {
  if (data.by_day.length === 0) {
    return (
      <Empty>
        No Claude Code usage metrics in this range. Enable Claude Code telemetry and point it at
        this server.
      </Empty>
    )
  }
  const { totals } = data
  const stats = [
    ["Estimated cost", formatCost(totals.cost_usd)],
    ["Sessions", formatCount(totals.sessions)],
    ["Input tokens", formatCount(totals.input_tokens)],
    ["Output tokens", formatCount(totals.output_tokens)],
    ["Cache read tokens", formatCount(totals.cache_read_tokens)],
    ["Cache write tokens", formatCount(totals.cache_creation_tokens)],
  ]
  const trendData = [...data.by_day]
    .reverse()
    .map((day) => ({ label: day.name.slice(5), value: Number(day.cost_usd.toFixed(2)) }))

  return (
    <>
      <Stats stats={stats} />
      {trendData.length > 1 && (
        <Chart
          type="line"
          ariaLabel="Claude Code daily cost trend"
          data={trendData}
        />
      )}
      <Breakdown title="By model" column="Model" groups={data.by_model} />
      {data.models_truncated && (
        <Banner
          variant="warn"
          description="Only the most expensive models are listed. Totals include all of them."
        />
      )}
      {data.by_host && data.by_host.length > 0 && (
        <Breakdown title="By host" column="Host" groups={data.by_host} />
      )}
      <Breakdown title="By day (UTC)" column="Day" groups={data.by_day} />
    </>
  )
}

function Breakdown({ title, column, groups }: { title: string; column: string; groups: UsageGroup[] }) {
  return (
    <section className="grid gap-2" aria-label={title}>
      <h3 className="aurora-text-eyebrow m-0">{title}</h3>
      <DataTable
        data={groups.map((group) => ({
          name: group.name,
          cost: formatCost(group.cost_usd),
          sessions: formatCount(group.sessions),
          input: formatCount(group.input_tokens),
          output: formatCount(group.output_tokens),
          cacheRead: formatCount(group.cache_read_tokens),
          cacheWrite: formatCount(group.cache_creation_tokens),
        }))}
        columns={[
          // The sort button also gives keyboard users a way into the table when it scrolls
          // sideways. Other columns hold formatted text, which would sort wrongly.
          { key: "name", label: column, sortable: true },
          { key: "cost", label: "Cost" },
          { key: "sessions", label: "Sessions" },
          { key: "input", label: "Input" },
          { key: "output", label: "Output" },
          { key: "cacheRead", label: "Cache read" },
          { key: "cacheWrite", label: "Cache write" },
        ]}
      />
    </section>
  )
}
