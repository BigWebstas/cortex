"use client"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { type Column, DataTable } from "@/components/ui/aurora/data-table"
import {
  type DockerHostStatus,
  type DockerHostsHealthSummary,
  formatInteger,
} from "../../lib/health/api"
import { When } from "../observatory/shared"

const DOCKER_STATUS_TONE: Record<string, BadgeTone> = {
  connected: "success",
  connecting: "cyan",
  reconnecting: "warn",
  unreachable: "error",
  disabled: "neutral",
}

type DockerRow = Record<string, unknown> & {
  name: string
  status: string
  raw: DockerHostStatus
}

const COLUMNS: Column<DockerRow>[] = [
  {
    key: "name",
    label: "Host",
    sortable: true,
    render: (_v, { raw }) => <span className="font-semibold aurora-mono">{raw.name}</span>,
  },
  {
    key: "endpoint",
    label: "Endpoint",
    render: (_v, { raw }) => <span className="aurora-mono text-xs">{raw.endpoint}</span>,
  },
  {
    key: "status",
    label: "Status",
    sortable: true,
    render: (_v, { raw }) => (
      <Badge tone={DOCKER_STATUS_TONE[raw.status] ?? "neutral"}>{raw.status}</Badge>
    ),
  },
  {
    key: "containers",
    label: "Containers",
    render: (_v, { raw }) => (
      <span className="aurora-mono text-xs">
        {raw.container_count !== null ? formatInteger(raw.container_count) : "Unknown"}
      </span>
    ),
  },
  {
    key: "lastConnected",
    label: "Last connected",
    render: (_v, { raw }) =>
      raw.last_connected_at ? (
        <span className="text-xs">
          <When value={raw.last_connected_at} />
        </span>
      ) : (
        <span className="text-xs text-[var(--aurora-text-muted)]">Never</span>
      ),
  },
  {
    key: "reconnects",
    label: "Reconnects / failures",
    render: (_v, { raw }) => (
      <span className="aurora-mono text-xs">
        {formatInteger(raw.reconnect_count)} / {formatInteger(raw.failure_count)}
      </span>
    ),
  },
  {
    key: "lastError",
    label: "Last error",
    render: (_v, { raw }) =>
      raw.last_error ? (
        <div className="grid gap-0.5 text-xs text-[var(--aurora-error)] aurora-mono">
          <span>{raw.last_error}</span>
          {raw.last_error_at ? (
            <span className="text-[var(--aurora-text-muted)]">
              <When value={raw.last_error_at} />
            </span>
          ) : null}
        </div>
      ) : (
        <span className="text-xs text-[var(--aurora-text-muted)]">None</span>
      ),
  },
]

export function DockerHostsPanel({ summary }: { summary: DockerHostsHealthSummary }) {
  const rows: DockerRow[] = summary.hosts.map((raw) => ({
    name: raw.name,
    status: raw.status,
    raw,
  }))

  return (
    <section className="grid gap-3" aria-labelledby="health-docker-heading">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 id="health-docker-heading" className="m-0 text-lg font-bold">
            Docker hosts (CORTEX_DOCKER_HOSTS)
          </h2>
          <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
            Live connection status for each configured central Docker log-pull endpoint.
          </p>
        </div>
        <Badge tone={summary.enabled ? "success" : "neutral"}>
          {summary.enabled ? "Docker ingest enabled" : "Docker ingest disabled"}
        </Badge>
      </div>

      {summary.hosts.length === 0 ? (
        <Card>
          <CardContent className="p-5 text-sm text-[var(--aurora-text-muted)]">
            No CORTEX_DOCKER_HOSTS endpoints configured on this server.
          </CardContent>
        </Card>
      ) : (
        <DataTable columns={COLUMNS} data={rows} />
      )}
    </section>
  )
}
