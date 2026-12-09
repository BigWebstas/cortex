import AxeBuilder from "@axe-core/playwright"
import { expect, test } from "@playwright/test"

const sampleHealth = {
  generated_at: "2026-12-08T23:00:00.000Z",
  database: {
    db_path: "/data/cortex.db",
    journal_mode: "wal",
    page_size: 4096,
    page_count: 100000,
    freelist_count: 500,
    logical_size_bytes: 407552000,
    physical_size_bytes: 520000000,
    max_db_size_mb: 1024,
    recovery_db_size_mb: 800,
    free_disk_bytes: 5368709120,
    min_free_disk_mb: 512,
    recovery_free_disk_mb: 1024,
    wal_size_bytes: 120000000,
    shm_size_bytes: 32768,
    wal_estimated_frames: 29126,
    wal_checkpoint_mb: 64,
    wal_checkpoint_threshold_bytes: 67108864,
    wal_checkpoint: {
      last_checkpoint_at: "2026-12-08T22:55:00.000Z",
      last_mode: "passive",
      last_busy: 1,
      last_log_frames: 29126,
      last_checkpointed_frames: 15000,
      last_complete: false,
      incomplete_count: 2,
      error_count: 0,
      last_error: null,
    },
    write_blocked: false,
    write_blocks: {
      transitions: 1,
      blocked_events: 4,
      last_blocked_at: "2026-12-08T20:00:00.000Z",
    },
    writer_logs_retained_current: 0,
    writer_logs_discarded: 0,
    writer_flush_failures: 4,
    ingest_queue_depth: 12,
    ingest_queue_capacity: 10000,
  },
  fleet: [
    {
      hostname: "archie",
      host_id: "hb-archie",
      status: "pressure",
      pressure: ["disk_capacity_pressure"],
      last_heartbeat_at: "2026-12-08T22:59:00.000Z",
      last_received_at: "2026-12-08T22:59:01.000Z",
      last_log_at: "2026-12-08T22:59:00.000Z",
      agent_version: "3.18.1",
      os: "linux",
      architecture: "x86_64",
      spool_depth: 18,
      disks: [
        {
          mountpoint: "/",
          filesystem: "ext4",
          total_bytes: 100000000000,
          available_bytes: 1073741824,
          used_percent: 98.9,
        },
      ],
      lowest_free_disk_bytes: 1073741824,
      max_disk_used_percent: 98.9,
    },
    {
      hostname: "syslog-only",
      host_id: null,
      status: "unknown",
      pressure: [],
      last_heartbeat_at: null,
      last_received_at: null,
      last_log_at: "2026-12-08T22:58:00.000Z",
      agent_version: null,
      os: null,
      architecture: null,
      spool_depth: null,
      disks: [],
      lowest_free_disk_bytes: null,
      max_disk_used_percent: null,
    },
  ],
  gaps_and_losses: {
    explicit_gaps: [
      {
        hostname: "archie",
        observed_at: "2026-12-04T14:20:00.000Z",
        received_at: "2026-12-04T14:25:00.000Z",
        reason_code: "spool_eviction",
        from_sequence: 100,
        to_sequence: 149,
        dropped_count: 50,
        message: "syslog forwarding retention gap: sequence 100 through 149 (spool_eviction)",
      },
    ],
    silent_streams: [],
    runtime_losses: {
      writer_logs_discarded: 0,
      syslog_udp_packets_dropped_queue_full: 0,
      syslog_tcp_lines_dropped_oversize: 0,
      ingest_enqueue_errors: 0,
      docker_ingest_parse_errors: 0,
      docker_ingest_stream_failures: 2,
    },
  },
  source_coverage: {
    providers: [
      { id: "claude", label: "Claude Code" },
      { id: "codex", label: "Codex" },
      { id: "gemini", label: "Gemini" },
      { id: "antigravity", label: "Antigravity" },
    ],
    rows: [
      {
        hostname: "archie",
        cells: [
          {
            provider: "claude",
            coverage: "observed",
            last_seen_at: "2026-12-08T22:55:00.000Z",
            observed_events: 142,
            sources: ["transcript", "otlp"],
          },
          { provider: "codex", coverage: "unknown", last_seen_at: null, observed_events: null, sources: [] },
          { provider: "gemini", coverage: "unknown", last_seen_at: null, observed_events: null, sources: [] },
          {
            provider: "antigravity",
            coverage: "stale",
            last_seen_at: "2026-12-05T10:00:00.000Z",
            observed_events: 19,
            sources: ["transcript"],
          },
        ],
      },
    ],
  },
  docker_hosts: {
    enabled: true,
    hosts: [
      {
        name: "zeus",
        endpoint: "http://10.0.0.10:2375",
        status: "connected",
        container_count: 14,
        last_connected_at: "2026-12-08T22:59:00.000Z",
        last_event_at: "2026-12-08T22:58:00.000Z",
        last_error_at: null,
        last_error: null,
        reconnect_count: 0,
        failure_count: 0,
      },
      {
        name: "hercules",
        endpoint: "http://10.0.0.12:2375",
        status: "unreachable",
        container_count: null,
        last_connected_at: null,
        last_event_at: null,
        last_error_at: "2026-12-08T22:59:30.000Z",
        last_error: "connection refused",
        reconnect_count: 5,
        failure_count: 5,
      },
    ],
  },
}

test("renders System Health dashboard with DB/WAL, host disks, gaps, coverage matrix, and Docker hosts", async ({
  page,
}) => {
  await page.route("**/api/system-health", (route) => route.fulfill({ json: sampleHealth }))

  await page.goto("/app/health/")
  await page.getByLabel("Bearer token").fill("read-token")
  await page.getByRole("button", { name: "Connect" }).click()

  await expect(page.getByRole("heading", { name: "Server database & WAL" })).toBeVisible()
  await expect(page.getByText("~29,126 frames")).toBeVisible()
  await expect(page.getByText("1.00 GiB free", { exact: true })).toBeVisible()
  await expect(page.getByText("spool_eviction")).toBeVisible()
  await expect(page.getByRole("heading", { name: "Source coverage matrix" })).toBeVisible()
  await expect(page.getByRole("heading", { name: "Docker hosts (CORTEX_DOCKER_HOSTS)" })).toBeVisible()
  await expect(page.getByText("connection refused")).toBeVisible()
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([])
})
