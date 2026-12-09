"use client"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { type Column, DataTable } from "@/components/ui/aurora/data-table"
import {
  type FleetHostHealthRow,
  formatBytes,
  formatInteger,
  formatPercent,
} from "../../lib/health/api"
import { When } from "../observatory/shared"

const STATUS_TONE: Record<string, BadgeTone> = {
  ok: "success",
  pressure: "warn",
  partial: "warn",
  late: "error",
  unknown: "neutral",
}

function diskTone(usedPercent: number | null, availableBytes: number | null): BadgeTone {
  if (usedPercent === null && availableBytes === null) return "neutral"
  if (
    (usedPercent !== null && usedPercent >= 90) ||
    (availableBytes !== null && availableBytes < 2 * 1024 ** 3)
  ) {
    return "error"
  }
  if (
    (usedPercent !== null && usedPercent >= 80) ||
    (availableBytes !== null && availableBytes < 10 * 1024 ** 3)
  ) {
    return "warn"
  }
  return "success"
}

type FleetTableRow = Record<string, unknown> & {
  hostname: string
  status: string
  spoolSort: number
  freeDiskSort: number
  raw: FleetHostHealthRow
}

const COLUMNS: Column<FleetTableRow>[] = [
  {
    key: "hostname",
    label: "Host",
    sortable: true,
    render: (_v, { raw }) => (
      <div>
        <div className="font-semibold aurora-mono">{raw.hostname}</div>
        {raw.os || raw.architecture ? (
          <div className="text-xs text-[var(--aurora-text-muted)]">
            {[raw.os, raw.architecture].filter(Boolean).join(" · ")}
          </div>
        ) : null}
      </div>
    ),
  },
  {
    key: "status",
    label: "Status",
    sortable: true,
    render: (_v, { raw }) => (
      <div className="flex flex-wrap gap-1">
        <Badge tone={STATUS_TONE[raw.status] ?? "neutral"}>{raw.status}</Badge>
        {raw.pressure.map((flag) => (
          <Badge key={flag} tone="warn">
            {flag}
          </Badge>
        ))}
      </div>
    ),
  },
  {
    key: "lastHeartbeat",
    label: "Last agent report",
    render: (_v, { raw }) => (
      <div className="text-xs">
        {raw.last_heartbeat_at ? (
          <When value={raw.last_heartbeat_at} />
        ) : (
          <span className="text-[var(--aurora-text-muted)]">Unknown</span>
        )}
        {raw.last_log_at ? (
          <div className="text-[var(--aurora-text-muted)]">
            Last log: <When value={raw.last_log_at} />
          </div>
        ) : null}
      </div>
    ),
  },
  {
    key: "agentVersion",
    label: "Agent version",
    render: (_v, { raw }) => (
      <span className="aurora-mono text-xs">
        {raw.agent_version ?? <span className="text-[var(--aurora-text-muted)]">Unknown</span>}
      </span>
    ),
  },
  {
    key: "spoolSort",
    label: "Spool depth",
    sortable: true,
    render: (_v, { raw }) =>
      raw.spool_depth !== null ? (
        <Badge tone={raw.spool_depth > 0 ? "warn" : "success"}>
          {formatInteger(raw.spool_depth)}
        </Badge>
      ) : (
        <span className="text-xs text-[var(--aurora-text-muted)]">Unknown</span>
      ),
  },
  {
    key: "freeDiskSort",
    label: "Free disk (lowest mount)",
    sortable: true,
    render: (_v, { raw }) =>
      raw.lowest_free_disk_bytes !== null ? (
        <div className="grid gap-1">
          <Badge tone={diskTone(raw.max_disk_used_percent, raw.lowest_free_disk_bytes)}>
            {formatBytes(raw.lowest_free_disk_bytes)} free
          </Badge>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Max used: {formatPercent(raw.max_disk_used_percent)}
          </span>
        </div>
      ) : (
        <span className="text-xs text-[var(--aurora-text-muted)]">Unknown</span>
      ),
  },
  {
    key: "mounts",
    label: "Reported mounts",
    render: (_v, { raw }) =>
      raw.disks.length === 0 ? (
        <span className="text-xs text-[var(--aurora-text-muted)]">Unknown</span>
      ) : (
        <ul className="m-0 p-0 list-none grid gap-1 text-xs">
          {raw.disks.slice(0, 4).map((disk) => (
            <li key={disk.mountpoint} className="aurora-mono">
              <span>{disk.mountpoint}</span>:{" "}
              <strong>{formatBytes(disk.available_bytes)}</strong> free
              {disk.total_bytes ? ` / ${formatBytes(disk.total_bytes)}` : ""}
              {disk.used_percent !== null ? ` (${formatPercent(disk.used_percent)} used)` : ""}
            </li>
          ))}
        </ul>
      ),
  },
]

export function FleetDiskPanel({ fleet }: { fleet: FleetHostHealthRow[] }) {
  const rows: FleetTableRow[] = fleet.map((raw) => ({
    hostname: raw.hostname,
    status: raw.status,
    spoolSort: raw.spool_depth ?? -1,
    freeDiskSort: raw.lowest_free_disk_bytes ?? Number.MAX_SAFE_INTEGER,
    raw,
  }))

  return (
    <section className="grid gap-3" aria-labelledby="health-fleet-heading">
      <div>
        <h2 id="health-fleet-heading" className="m-0 text-lg font-bold">
          Fleet, ingest health &amp; host disk space
        </h2>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
          One row per known host with agent heartbeat recency, version, spool depth, and reported
          free disk space. Unreported fields display as Unknown rather than zero.
        </p>
      </div>

      {fleet.length === 0 ? (
        <Card>
          <CardContent className="p-5 text-sm">
            No hosts have reported heartbeats or logs yet.
          </CardContent>
        </Card>
      ) : (
        <DataTable columns={COLUMNS} data={rows} />
      )}
    </section>
  )
}
