//! Service-layer aggregation for the System Health surface (`GET /api/system-health`).

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use super::*;
use crate::db::{ExplicitIngestGap, FleetHostHealthRow, SilentStreamRow, SourceCoverageMatrix};
use crate::observability::{DockerHostStatus, WalCheckpointSnapshot, WriteBlockSnapshot};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseHealthSummary {
    pub db_path: String,
    pub journal_mode: String,
    pub page_size: i64,
    pub page_count: i64,
    pub freelist_count: i64,
    pub logical_size_bytes: u64,
    pub physical_size_bytes: u64,
    pub max_db_size_mb: u64,
    pub recovery_db_size_mb: u64,
    pub free_disk_bytes: Option<u64>,
    pub min_free_disk_mb: u64,
    pub recovery_free_disk_mb: u64,
    pub wal_size_bytes: Option<u64>,
    pub shm_size_bytes: Option<u64>,
    pub wal_estimated_frames: Option<u64>,
    pub wal_checkpoint_mb: u64,
    pub wal_checkpoint_threshold_bytes: u64,
    pub wal_checkpoint: WalCheckpointSnapshot,
    pub write_blocked: bool,
    pub write_blocks: WriteBlockSnapshot,
    pub writer_logs_retained_current: usize,
    pub writer_logs_discarded: u64,
    pub writer_flush_failures: u64,
    pub ingest_queue_depth: usize,
    pub ingest_queue_capacity: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeLossCounters {
    pub writer_logs_discarded: u64,
    pub syslog_udp_packets_dropped_queue_full: u64,
    pub syslog_tcp_lines_dropped_oversize: u64,
    pub ingest_enqueue_errors: u64,
    pub docker_ingest_parse_errors: u64,
    pub docker_ingest_stream_failures: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GapsAndLossesSummary {
    pub explicit_gaps: Vec<ExplicitIngestGap>,
    pub silent_streams: Vec<SilentStreamRow>,
    pub runtime_losses: RuntimeLossCounters,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockerHostsHealthSummary {
    pub enabled: bool,
    pub hosts: Vec<DockerHostStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemHealthResponse {
    pub generated_at: String,
    pub database: DatabaseHealthSummary,
    pub fleet: Vec<FleetHostHealthRow>,
    pub gaps_and_losses: GapsAndLossesSummary,
    pub source_coverage: SourceCoverageMatrix,
    pub docker_hosts: DockerHostsHealthSummary,
}

impl CortexService {
    pub async fn system_health(&self) -> ServiceResult<SystemHealthResponse> {
        let storage = self.storage.clone();
        let observability = Arc::clone(&self.observability);
        let docker_cfg = self.docker_ingest_config.clone();

        self.with_heavy_read_permit("system_health", || async move {
            let obs_snapshot = observability.snapshot();
            let health_telemetry = observability.system_health.snapshot();
            let storage_for_db = storage.clone();

            let (db_health, fleet, explicit_gaps, silent_streams, source_coverage) = self
                .run_db("system_health.query", move |pool| {
                    let page_count = db::db_pragma_i64(pool, db::PragmaName("page_count"))?;
                    let freelist_count = db::db_pragma_i64(pool, db::PragmaName("freelist_count"))?;
                    let page_size = db::db_pragma_i64(pool, db::PragmaName("page_size"))?;
                    let journal_mode = db::db_pragma_string(pool, db::PragmaName("journal_mode"))?;
                    let storage_metrics = db::get_storage_metrics(pool, &storage_for_db)?;
                    let wal_size_bytes =
                        std::fs::metadata(db::sqlite_sidecar_path(&storage_for_db.db_path, "wal"))
                            .ok()
                            .map(|m| m.len());
                    let shm_size_bytes =
                        std::fs::metadata(db::sqlite_sidecar_path(&storage_for_db.db_path, "shm"))
                            .ok()
                            .map(|m| m.len());
                    let wal_estimated_frames = estimate_wal_frames(wal_size_bytes, page_size);
                    let write_blocked = obs_snapshot.writer_storage_blocked
                        || db::exceeds_trigger(&storage_metrics, &storage_for_db);

                    let db_health = DatabaseHealthSummary {
                        db_path: storage_for_db.db_path.display().to_string(),
                        journal_mode,
                        page_size,
                        page_count,
                        freelist_count,
                        logical_size_bytes: storage_metrics.logical_db_size_bytes,
                        physical_size_bytes: storage_metrics.physical_db_size_bytes,
                        max_db_size_mb: storage_for_db.max_db_size_mb,
                        recovery_db_size_mb: storage_for_db.recovery_db_size_mb,
                        free_disk_bytes: storage_metrics.free_disk_bytes,
                        min_free_disk_mb: storage_for_db.min_free_disk_mb,
                        recovery_free_disk_mb: storage_for_db.recovery_free_disk_mb,
                        wal_size_bytes,
                        shm_size_bytes,
                        wal_estimated_frames,
                        wal_checkpoint_mb: storage_for_db.wal_checkpoint_mb,
                        wal_checkpoint_threshold_bytes: storage_for_db
                            .wal_checkpoint_threshold_bytes(),
                        wal_checkpoint: health_telemetry.wal_checkpoint,
                        write_blocked,
                        write_blocks: health_telemetry.write_blocks,
                        writer_logs_retained_current: obs_snapshot.writer_logs_retained_current,
                        writer_logs_discarded: obs_snapshot.writer_logs_discarded,
                        writer_flush_failures: obs_snapshot.writer_flush_failures,
                        ingest_queue_depth: obs_snapshot.ingest_queue_depth,
                        ingest_queue_capacity: obs_snapshot.ingest_queue_capacity,
                    };

                    let fleet = db::query_fleet_health(pool)?;
                    let explicit_gaps = db::query_explicit_gaps(pool, 50)?;
                    let silent_streams = db::query_silent_streams(pool, 50)?;
                    let source_coverage = db::query_source_coverage_matrix(pool)?;

                    Ok((
                        db_health,
                        fleet,
                        explicit_gaps,
                        silent_streams,
                        source_coverage,
                    ))
                })
                .await?;

            let mut docker_hosts = health_telemetry.docker_hosts;
            if docker_hosts.is_empty() && !docker_cfg.hosts.is_empty() {
                docker_hosts = docker_cfg
                    .hosts
                    .iter()
                    .map(|h| DockerHostStatus {
                        name: h.name.clone(),
                        endpoint: crate::observability::system_health::redact_endpoint(&h.base_url),
                        status: if docker_cfg.enabled {
                            "connecting"
                        } else {
                            "disabled"
                        }
                        .to_string(),
                        container_count: None,
                        last_connected_at: None,
                        last_event_at: None,
                        last_error_at: None,
                        last_error: None,
                        reconnect_count: 0,
                        failure_count: 0,
                    })
                    .collect();
            }

            Ok(SystemHealthResponse {
                generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                database: db_health,
                fleet,
                gaps_and_losses: GapsAndLossesSummary {
                    explicit_gaps,
                    silent_streams,
                    runtime_losses: RuntimeLossCounters {
                        writer_logs_discarded: obs_snapshot.writer_logs_discarded,
                        syslog_udp_packets_dropped_queue_full: obs_snapshot
                            .syslog_udp_packets_dropped_queue_full,
                        syslog_tcp_lines_dropped_oversize: obs_snapshot
                            .syslog_tcp_lines_dropped_oversize,
                        ingest_enqueue_errors: obs_snapshot.ingest_enqueue_errors,
                        docker_ingest_parse_errors: obs_snapshot.docker_ingest_parse_errors,
                        docker_ingest_stream_failures: obs_snapshot.docker_ingest_stream_failures,
                    },
                },
                source_coverage,
                docker_hosts: DockerHostsHealthSummary {
                    enabled: docker_cfg.enabled,
                    hosts: docker_hosts,
                },
            })
        })
        .await
    }
}

/// SQLite WAL file layout: 32-byte header followed by frames of (24 + page_size) bytes.
pub(crate) fn estimate_wal_frames(wal_size_bytes: Option<u64>, page_size: i64) -> Option<u64> {
    let wal_bytes = wal_size_bytes?;
    if page_size <= 0 {
        return None;
    }
    if wal_bytes <= 32 {
        return Some(0);
    }
    let frame_size = 24u64.saturating_add(page_size as u64);
    Some((wal_bytes - 32) / frame_size)
}
