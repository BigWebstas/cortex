"use client"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Card, CardContent } from "@/components/ui/aurora/card"
import { type Column, DataTable } from "@/components/ui/aurora/data-table"
import {
  type ExplicitIngestGap,
  type GapsAndLossesSummary,
  type SourceCoverageCell,
  type SourceCoverageMatrix,
  formatDurationSeconds,
  formatInteger,
} from "../../lib/health/api"
import { When } from "../observatory/shared"

const COVERAGE_TONE: Record<string, BadgeTone> = {
  observed: "success",
  stale: "warn",
  unknown: "neutral",
}

type GapTableRow = Record<string, unknown> & {
  observed_at: string
  hostname: string
  reason_code: string
  raw: ExplicitIngestGap
}

const GAP_COLUMNS: Column<GapTableRow>[] = [
  {
    key: "observed_at",
    label: "Observed",
    sortable: true,
    render: (_v, { raw }) => (
      <span className="text-xs">
        <When value={raw.observed_at} />
      </span>
    ),
  },
  {
    key: "hostname",
    label: "Source / host",
    sortable: true,
    render: (_v, { raw }) => <span className="aurora-mono text-xs">{raw.hostname}</span>,
  },
  {
    key: "reason_code",
    label: "Reason",
    sortable: true,
    render: (_v, { raw }) => <Badge tone="error">{raw.reason_code}</Badge>,
  },
  {
    key: "window",
    label: "Sequence window",
    render: (_v, { raw }) => (
      <span className="aurora-mono text-xs">
        {raw.from_sequence !== null && raw.to_sequence !== null
          ? `${raw.from_sequence}–${raw.to_sequence} (${formatInteger(raw.dropped_count)} records)`
          : "Unknown"}
      </span>
    ),
  },
  {
    key: "detail",
    label: "Detail",
    render: (_v, { raw }) => (
      <span className="text-xs text-[var(--aurora-text-muted)]">{raw.message}</span>
    ),
  },
]

export function GapsAndLossesPanel({ summary }: { summary: GapsAndLossesSummary }) {
  const { runtime_losses: losses } = summary
  const totalRuntimeLosses =
    losses.writer_logs_discarded +
    losses.syslog_udp_packets_dropped_queue_full +
    losses.syslog_tcp_lines_dropped_oversize +
    losses.ingest_enqueue_errors +
    losses.docker_ingest_parse_errors +
    losses.docker_ingest_stream_failures

  const gapRows: GapTableRow[] = summary.explicit_gaps.map((raw) => ({
    observed_at: raw.observed_at,
    hostname: raw.hostname,
    reason_code: raw.reason_code,
    raw,
  }))

  return (
    <section className="grid gap-3" aria-labelledby="health-gaps-heading">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 id="health-gaps-heading" className="m-0 text-lg font-bold">
            Explicit gaps &amp; ingest losses
          </h2>
          <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
            Forwarder-reported retention gaps, silent ingest streams, and server-side drop counters.
          </p>
        </div>
        <Badge
          tone={
            summary.explicit_gaps.length > 0 || totalRuntimeLosses > 0
              ? "error"
              : summary.silent_streams.length > 0
                ? "warn"
                : "success"
          }
        >
          {summary.explicit_gaps.length} explicit gaps · {summary.silent_streams.length} silent
          streams
        </Badge>
      </div>

      <dl className="m-0 grid grid-cols-2 gap-3 lg:grid-cols-6">
        {[
          ["Writer discarded", losses.writer_logs_discarded],
          ["UDP queue drops", losses.syslog_udp_packets_dropped_queue_full],
          ["TCP oversize drops", losses.syslog_tcp_lines_dropped_oversize],
          ["Enqueue errors", losses.ingest_enqueue_errors],
          ["Docker parse errors", losses.docker_ingest_parse_errors],
          ["Docker stream fails", losses.docker_ingest_stream_failures],
        ].map(([label, value]) => (
          <div key={String(label)} className="aurora-surface p-3 grid gap-1">
            <dt className="aurora-meta-label">{label}</dt>
            <dd className="m-0 text-lg font-bold aurora-mono">{formatInteger(Number(value))}</dd>
          </div>
        ))}
      </dl>

      {summary.explicit_gaps.length > 0 ? (
        <DataTable columns={GAP_COLUMNS} data={gapRows} />
      ) : (
        <Card>
          <CardContent className="p-4 text-sm text-[var(--aurora-text-muted)]">
            No explicit forwarding gap markers recorded in the retained log window.
          </CardContent>
        </Card>
      )}

      {summary.silent_streams.length > 0 && (
        <Card>
          <CardContent className="p-4 grid gap-2">
            <h3 className="aurora-text-eyebrow m-0">Silent streams (&gt; 1h without events)</h3>
            <ul className="m-0 p-0 list-none grid gap-1.5 text-xs">
              {summary.silent_streams.map((stream) => (
                <li
                  key={`${stream.hostname}:${stream.source_kind}`}
                  className="flex flex-wrap items-center gap-2"
                >
                  <Badge tone="warn">silent {formatDurationSeconds(stream.age_secs)}</Badge>
                  <span className="aurora-mono font-semibold">{stream.hostname}</span>
                  <span className="aurora-mono text-[var(--aurora-text-muted)]">
                    {stream.source_kind}
                  </span>
                  <span className="text-[var(--aurora-text-muted)]">
                    last seen <When value={stream.last_seen_at} />
                  </span>
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      )}
    </section>
  )
}

type CoverageRow = Record<string, unknown> & {
  hostname: string
  cellsByProvider: Record<string, SourceCoverageCell>
}

export function SourceCoveragePanel({ matrix }: { matrix: SourceCoverageMatrix }) {
  const columns: Column<CoverageRow>[] = [
    {
      key: "hostname",
      label: "Host",
      sortable: true,
      render: (_v, row) => <span className="font-semibold aurora-mono">{row.hostname}</span>,
    },
    ...matrix.providers.map(
      (provider): Column<CoverageRow> => ({
        key: provider.id,
        label: provider.label,
        render: (_v, row) => {
          const cell = row.cellsByProvider[provider.id]
          if (!cell) return <Badge tone="neutral">Unknown</Badge>
          return (
            <div className="grid gap-1">
              <Badge tone={COVERAGE_TONE[cell.coverage] ?? "neutral"}>
                {cell.coverage === "observed"
                  ? "Observed"
                  : cell.coverage === "stale"
                    ? "Stale (>24h)"
                    : "Unknown"}
              </Badge>
              {cell.observed_events !== null ? (
                <span className="text-xs text-[var(--aurora-text-muted)]">
                  {formatInteger(cell.observed_events)} events
                  {cell.sources.length > 0 ? ` (${cell.sources.join(", ")})` : ""}
                </span>
              ) : null}
              {cell.last_seen_at ? (
                <span className="text-xs text-[var(--aurora-text-muted)]">
                  <When value={cell.last_seen_at} />
                </span>
              ) : null}
            </div>
          )
        },
      }),
    ),
  ]

  const rows: CoverageRow[] = matrix.rows.map((row) => {
    const cellsByProvider: Record<string, SourceCoverageCell> = {}
    for (const cell of row.cells) {
      cellsByProvider[cell.provider] = cell
    }
    return { hostname: row.hostname, cellsByProvider }
  })

  return (
    <section className="grid gap-3" aria-labelledby="health-coverage-heading">
      <div>
        <h2 id="health-coverage-heading" className="m-0 text-lg font-bold">
          Source coverage matrix
        </h2>
        <p className="m-0 text-[13px] text-[var(--aurora-text-muted)]">
          Observed AI provider delivery per host. &ldquo;Unknown&rdquo; means no data has arrived
          from that provider on that host — it is intentionally distinct from confirmed zero
          activity.
        </p>
      </div>

      {matrix.rows.length === 0 ? (
        <Card>
          <CardContent className="p-5 text-sm">
            No hosts available for source coverage yet.
          </CardContent>
        </Card>
      ) : (
        <DataTable columns={columns} data={rows} />
      )}
    </section>
  )
}
