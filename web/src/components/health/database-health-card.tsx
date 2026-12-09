"use client"

import { Badge, type BadgeTone } from "@/components/ui/aurora/badge"
import { Banner } from "@/components/ui/aurora/banner"
import { Card, CardContent } from "@/components/ui/aurora/card"
import {
  type DatabaseHealthSummary,
  formatBytes,
  formatInteger,
} from "../../lib/health/api"
import { When } from "../observatory/shared"

const MIB = 1024 * 1024

export function DatabaseHealthCard({ database }: { database: DatabaseHealthSummary }) {
  const maxBytes = database.max_db_size_mb > 0 ? database.max_db_size_mb * MIB : null
  const dbUsagePct =
    maxBytes && maxBytes > 0
      ? Math.min(100, (database.logical_size_bytes / maxBytes) * 100)
      : null
  const walOverThreshold =
    database.wal_size_bytes !== null &&
    database.wal_checkpoint_threshold_bytes > 0 &&
    database.wal_size_bytes >= database.wal_checkpoint_threshold_bytes
  const walHighFrames =
    database.wal_estimated_frames !== null && database.wal_estimated_frames >= 50_000
  const lowFreeDisk =
    database.free_disk_bytes !== null &&
    database.min_free_disk_mb > 0 &&
    database.free_disk_bytes <= database.recovery_free_disk_mb * MIB

  const walTone: BadgeTone =
    walHighFrames || database.wal_checkpoint.error_count > 0
      ? "error"
      : walOverThreshold || database.wal_checkpoint.incomplete_count > 0
        ? "warn"
        : "success"

  const writeTone: BadgeTone = database.write_blocked
    ? "error"
    : database.write_blocks.transitions > 0 || database.writer_logs_retained_current > 0
      ? "warn"
      : "success"

  const checkpointSummary = database.wal_checkpoint.last_checkpoint_at
    ? `${database.wal_checkpoint.last_mode ?? "passive"} · ${
        database.wal_checkpoint.last_complete ? "complete" : "incomplete"
      } (${formatInteger(database.wal_checkpoint.last_checkpointed_frames)} / ${formatInteger(
        database.wal_checkpoint.last_log_frames,
      )} frames)`
    : "No checkpoint recorded in this process yet"

  return (
    <section className="grid gap-3" aria-labelledby="health-db-heading">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h2 id="health-db-heading" className="m-0 text-lg font-bold">
            Server database &amp; WAL
          </h2>
          <p className="m-0 text-[13px] text-[var(--aurora-text-muted)] aurora-mono">
            {database.db_path} ({database.journal_mode})
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Badge tone={writeTone}>
            {database.write_blocked ? "Writes blocked" : "Writes healthy"}
          </Badge>
          <Badge tone={walTone}>
            WAL: {formatBytes(database.wal_size_bytes)}
          </Badge>
        </div>
      </div>

      {database.write_blocked && (
        <Banner
          variant="error"
          description="Storage guardrails are actively blocking writes. Check database size against CORTEX_MAX_DB_SIZE_MB and server free disk space."
        />
      )}
      {walHighFrames && (
        <Banner
          variant="error"
          description={`WAL has grown to ~${formatInteger(database.wal_estimated_frames)} frames (${formatBytes(database.wal_size_bytes)}). A long-lived reader or stalled checkpoint may be preventing WAL truncation.`}
        />
      )}
      {lowFreeDisk && !database.write_blocked && (
        <Banner
          variant="warn"
          description={`Server free disk (${formatBytes(database.free_disk_bytes)}) is near the guardrail floor (${database.min_free_disk_mb} MiB min / ${database.recovery_free_disk_mb} MiB recovery).`}
        />
      )}

      <dl className="m-0 grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <div className="aurora-surface p-4 grid gap-1.5 content-start">
          <dt className="aurora-meta-label">Database size vs cap</dt>
          <dd className="m-0 text-xl font-bold">
            {formatBytes(database.logical_size_bytes)}
            {maxBytes ? (
              <span className="text-sm font-normal text-[var(--aurora-text-muted)]">
                {" "}
                / {formatBytes(maxBytes)}
              </span>
            ) : null}
          </dd>
          {dbUsagePct !== null ? (
            <div
              className="h-2 w-full rounded bg-[var(--aurora-panel-medium)] overflow-hidden"
              role="progressbar"
              aria-label="Database size against CORTEX_MAX_DB_SIZE_MB"
              aria-valuenow={Math.round(dbUsagePct)}
              aria-valuemin={0}
              aria-valuemax={100}
            >
              <div
                className="h-full"
                style={{
                  width: `${dbUsagePct.toFixed(1)}%`,
                  background:
                    dbUsagePct >= 90
                      ? "var(--aurora-error)"
                      : dbUsagePct >= 75
                        ? "var(--aurora-warn)"
                        : "var(--aurora-accent-primary)",
                }}
              />
            </div>
          ) : null}
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Physical (incl. WAL/SHM): {formatBytes(database.physical_size_bytes)}
            {database.max_db_size_mb === 0 ? " · cap disabled" : ""}
          </span>
        </div>

        <div className="aurora-surface p-4 grid gap-1.5 content-start">
          <dt className="aurora-meta-label">WAL &amp; checkpoint state</dt>
          <dd className="m-0 text-xl font-bold">
            {formatBytes(database.wal_size_bytes)}
          </dd>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            ~{formatInteger(database.wal_estimated_frames)} frames · threshold{" "}
            {database.wal_checkpoint_mb > 0 ? `${database.wal_checkpoint_mb} MiB` : "disabled"}
          </span>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            {checkpointSummary}
            {database.wal_checkpoint.last_checkpoint_at ? (
              <>
                {" · "}
                <When value={database.wal_checkpoint.last_checkpoint_at} />
              </>
            ) : null}
          </span>
          {(database.wal_checkpoint.incomplete_count > 0 ||
            database.wal_checkpoint.error_count > 0) && (
            <span className="text-xs text-[var(--aurora-warn)]">
              Incomplete: {formatInteger(database.wal_checkpoint.incomplete_count)} · Errors:{" "}
              {formatInteger(database.wal_checkpoint.error_count)}
            </span>
          )}
        </div>

        <div className="aurora-surface p-4 grid gap-1.5 content-start">
          <dt className="aurora-meta-label">Server free disk</dt>
          <dd className="m-0 text-xl font-bold">{formatBytes(database.free_disk_bytes)}</dd>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Guardrail floor:{" "}
            {database.min_free_disk_mb > 0
              ? `${database.min_free_disk_mb} MiB (recover at ${database.recovery_free_disk_mb} MiB)`
              : "disabled"}
          </span>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Freelist pages: {formatInteger(database.freelist_count)} /{" "}
            {formatInteger(database.page_count)}
          </span>
        </div>

        <div className="aurora-surface p-4 grid gap-1.5 content-start">
          <dt className="aurora-meta-label">Write blocks &amp; backlog</dt>
          <dd className="m-0 text-xl font-bold">
            {formatInteger(database.write_blocks.blocked_events)}{" "}
            <span className="text-sm font-normal text-[var(--aurora-text-muted)]">
              blocked flushes
            </span>
          </dd>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Transitions: {formatInteger(database.write_blocks.transitions)}
            {database.write_blocks.last_blocked_at ? (
              <>
                {" · last "}
                <When value={database.write_blocks.last_blocked_at} />
              </>
            ) : null}
          </span>
          <span className="text-xs text-[var(--aurora-text-muted)]">
            Retained: {formatInteger(database.writer_logs_retained_current)} · Discarded:{" "}
            {formatInteger(database.writer_logs_discarded)} · Queue:{" "}
            {formatInteger(database.ingest_queue_depth)}/{formatInteger(database.ingest_queue_capacity)}
          </span>
        </div>
      </dl>

      {database.wal_checkpoint.last_error && (
        <Card>
          <CardContent className="p-3 text-xs aurora-mono text-[var(--aurora-error)]">
            Last WAL checkpoint error: {database.wal_checkpoint.last_error}
          </CardContent>
        </Card>
      )}
    </section>
  )
}
