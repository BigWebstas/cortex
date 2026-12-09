// Typed client for the System Health REST route (`GET /api/system-health`).

export interface WalCheckpointSnapshot {
  last_checkpoint_at: string | null
  last_mode: string | null
  last_busy: number | null
  last_log_frames: number | null
  last_checkpointed_frames: number | null
  last_complete: boolean | null
  incomplete_count: number
  error_count: number
  last_error: string | null
}

export interface WriteBlockSnapshot {
  transitions: number
  blocked_events: number
  last_blocked_at: string | null
}

export interface DatabaseHealthSummary {
  db_path: string
  journal_mode: string
  page_size: number
  page_count: number
  freelist_count: number
  logical_size_bytes: number
  physical_size_bytes: number
  max_db_size_mb: number
  recovery_db_size_mb: number
  free_disk_bytes: number | null
  min_free_disk_mb: number
  recovery_free_disk_mb: number
  wal_size_bytes: number | null
  shm_size_bytes: number | null
  wal_estimated_frames: number | null
  wal_checkpoint_mb: number
  wal_checkpoint_threshold_bytes: number
  wal_checkpoint: WalCheckpointSnapshot
  write_blocked: boolean
  write_blocks: WriteBlockSnapshot
  writer_logs_retained_current: number
  writer_logs_discarded: number
  writer_flush_failures: number
  ingest_queue_depth: number
  ingest_queue_capacity: number
}

export interface HostDiskMount {
  mountpoint: string
  filesystem: string | null
  total_bytes: number | null
  available_bytes: number | null
  used_percent: number | null
}

export interface FleetHostHealthRow {
  hostname: string
  host_id: string | null
  status: "ok" | "pressure" | "partial" | "late" | "unknown" | string
  pressure: string[]
  last_heartbeat_at: string | null
  last_received_at: string | null
  last_log_at: string | null
  agent_version: string | null
  os: string | null
  architecture: string | null
  spool_depth: number | null
  disks: HostDiskMount[]
  lowest_free_disk_bytes: number | null
  max_disk_used_percent: number | null
}

export interface ExplicitIngestGap {
  hostname: string
  observed_at: string
  received_at: string
  reason_code: string
  from_sequence: number | null
  to_sequence: number | null
  dropped_count: number | null
  message: string
}

export interface SilentStreamRow {
  hostname: string
  source_kind: string
  last_seen_at: string
  age_secs: number
}

export interface RuntimeLossCounters {
  writer_logs_discarded: number
  syslog_udp_packets_dropped_queue_full: number
  syslog_tcp_lines_dropped_oversize: number
  ingest_enqueue_errors: number
  docker_ingest_parse_errors: number
  docker_ingest_stream_failures: number
}

export interface GapsAndLossesSummary {
  explicit_gaps: ExplicitIngestGap[]
  silent_streams: SilentStreamRow[]
  runtime_losses: RuntimeLossCounters
}

export interface SourceCoverageProvider {
  id: string
  label: string
}

export interface SourceCoverageCell {
  provider: string
  coverage: "observed" | "stale" | "unknown" | string
  last_seen_at: string | null
  observed_events: number | null
  sources: string[]
}

export interface SourceCoverageHostRow {
  hostname: string
  cells: SourceCoverageCell[]
}

export interface SourceCoverageMatrix {
  providers: SourceCoverageProvider[]
  rows: SourceCoverageHostRow[]
}

export interface DockerHostStatus {
  name: string
  endpoint: string
  status: "connected" | "connecting" | "reconnecting" | "unreachable" | "disabled" | string
  container_count: number | null
  last_connected_at: string | null
  last_event_at: string | null
  last_error_at: string | null
  last_error: string | null
  reconnect_count: number
  failure_count: number
}

export interface DockerHostsHealthSummary {
  enabled: boolean
  hosts: DockerHostStatus[]
}

export interface SystemHealthResponse {
  generated_at: string
  database: DatabaseHealthSummary
  fleet: FleetHostHealthRow[]
  gaps_and_losses: GapsAndLossesSummary
  source_coverage: SourceCoverageMatrix
  docker_hosts: DockerHostsHealthSummary
}

export class HealthApiError extends Error {
  constructor(
    readonly status: number,
    detail: string,
  ) {
    super(detail ? `${status}: ${detail}` : `Request failed with status ${status}`)
    this.name = "HealthApiError"
  }
}

export async function getSystemHealth(
  token: string,
  signal?: AbortSignal,
): Promise<SystemHealthResponse> {
  const response = await fetch("/api/system-health", {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
    signal,
  })
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null)
    const detail = (body as { error?: unknown } | null)?.error
    throw new HealthApiError(response.status, typeof detail === "string" ? detail.slice(0, 240) : "")
  }
  return (await response.json()) as SystemHealthResponse
}

const COUNT = new Intl.NumberFormat("en-US")

export function formatInteger(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "Unknown"
  return COUNT.format(value)
}

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return "Unknown"
  if (bytes === 0) return "0 B"
  const units = ["B", "KiB", "MiB", "GiB", "TiB"]
  let value = bytes
  let idx = 0
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024
    idx += 1
  }
  const decimals = idx === 0 ? 0 : value >= 100 ? 0 : value >= 10 ? 1 : 2
  return `${value.toFixed(decimals)} ${units[idx]}`
}

export function formatPercent(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "Unknown"
  return `${value.toFixed(1)}%`
}

export function formatDurationSeconds(secs: number): string {
  if (!Number.isFinite(secs) || secs < 0) return "Unknown"
  if (secs < 60) return `${Math.round(secs)}s`
  if (secs < 3600) return `${Math.round(secs / 60)}m`
  if (secs < 86400) return `${(secs / 3600).toFixed(1)}h`
  return `${(secs / 86400).toFixed(1)}d`
}
