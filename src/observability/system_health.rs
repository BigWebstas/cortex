//! Runtime telemetry for the System Health surface: WAL checkpoint state,
//! storage write-block frequency, and per-Docker-host connection status.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::config::DockerHostConfig;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WalCheckpointSnapshot {
    pub last_checkpoint_at: Option<String>,
    pub last_mode: Option<String>,
    pub last_busy: Option<i64>,
    pub last_log_frames: Option<i64>,
    pub last_checkpointed_frames: Option<i64>,
    pub last_complete: Option<bool>,
    pub incomplete_count: u64,
    pub error_count: u64,
    pub last_error: Option<String>,
}

impl Default for WalCheckpointSnapshot {
    fn default() -> Self {
        Self {
            last_checkpoint_at: None,
            last_mode: None,
            last_busy: None,
            last_log_frames: None,
            last_checkpointed_frames: None,
            last_complete: None,
            incomplete_count: 0,
            error_count: 0,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WriteBlockSnapshot {
    pub transitions: u64,
    pub blocked_events: u64,
    pub last_blocked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockerHostStatus {
    pub name: String,
    pub endpoint: String,
    /// One of: `connecting`, `connected`, `reconnecting`, `unreachable`, `disabled`.
    pub status: String,
    pub container_count: Option<usize>,
    pub last_connected_at: Option<String>,
    pub last_event_at: Option<String>,
    pub last_error_at: Option<String>,
    pub last_error: Option<String>,
    pub reconnect_count: u64,
    pub failure_count: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemHealthTelemetrySnapshot {
    pub wal_checkpoint: WalCheckpointSnapshot,
    pub write_blocks: WriteBlockSnapshot,
    pub docker_hosts: Vec<DockerHostStatus>,
}

impl Default for WriteBlockSnapshot {
    fn default() -> Self {
        Self {
            transitions: 0,
            blocked_events: 0,
            last_blocked_at: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct SystemHealthTelemetry {
    wal_checkpoint: Mutex<WalCheckpointSnapshot>,
    write_blocked_transitions: AtomicU64,
    write_blocked_events: AtomicU64,
    last_write_blocked_at_ms: AtomicI64,
    docker_hosts: Mutex<BTreeMap<String, DockerHostStatus>>,
}

impl SystemHealthTelemetry {
    pub fn record_write_blocked(&self, newly_blocked: bool) {
        self.write_blocked_events.fetch_add(1, Ordering::Relaxed);
        if newly_blocked {
            self.write_blocked_transitions
                .fetch_add(1, Ordering::Relaxed);
        }
        self.last_write_blocked_at_ms
            .store(now_millis(), Ordering::Relaxed);
    }

    pub fn record_wal_checkpoint(
        &self,
        mode: &str,
        busy: i64,
        log_frames: i64,
        checkpointed_frames: i64,
    ) {
        let complete = busy == 0 && checkpointed_frames >= log_frames;
        let mut guard = self
            .wal_checkpoint
            .lock()
            .expect("wal_checkpoint mutex poisoned");
        guard.last_checkpoint_at = Some(now_iso());
        guard.last_mode = Some(mode.to_string());
        guard.last_busy = Some(busy);
        guard.last_log_frames = Some(log_frames);
        guard.last_checkpointed_frames = Some(checkpointed_frames);
        guard.last_complete = Some(complete);
        if !complete {
            guard.incomplete_count = guard.incomplete_count.saturating_add(1);
        } else {
            guard.last_error = None;
        }
    }

    pub fn record_wal_checkpoint_error(&self, mode: &str, error: &str) {
        let mut guard = self
            .wal_checkpoint
            .lock()
            .expect("wal_checkpoint mutex poisoned");
        guard.last_checkpoint_at = Some(now_iso());
        guard.last_mode = Some(mode.to_string());
        guard.last_complete = Some(false);
        guard.error_count = guard.error_count.saturating_add(1);
        guard.last_error = Some(truncate_error(error));
    }

    pub fn seed_docker_hosts(&self, hosts: &[DockerHostConfig], enabled: bool) {
        let mut guard = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned");
        for host in hosts {
            guard
                .entry(host.name.clone())
                .or_insert_with(|| DockerHostStatus {
                    name: host.name.clone(),
                    endpoint: redact_endpoint(&host.base_url),
                    status: if enabled { "connecting" } else { "disabled" }.to_string(),
                    container_count: None,
                    last_connected_at: None,
                    last_event_at: None,
                    last_error_at: None,
                    last_error: None,
                    reconnect_count: 0,
                    failure_count: 0,
                });
        }
    }

    pub fn record_docker_host_connected(&self, name: &str, endpoint: &str, container_count: usize) {
        let mut guard = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned");
        let entry = guard
            .entry(name.to_string())
            .or_insert_with(|| new_host_status(name, endpoint));
        entry.status = "connected".to_string();
        entry.container_count = Some(container_count);
        entry.last_connected_at = Some(now_iso());
        entry.last_error = None;
    }

    pub fn record_docker_host_event(&self, name: &str) {
        let mut guard = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned");
        if let Some(entry) = guard.get_mut(name) {
            entry.last_event_at = Some(now_iso());
        }
    }

    pub fn record_docker_host_reconnecting(&self, name: &str, endpoint: &str) {
        let mut guard = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned");
        let entry = guard
            .entry(name.to_string())
            .or_insert_with(|| new_host_status(name, endpoint));
        entry.status = "reconnecting".to_string();
        entry.reconnect_count = entry.reconnect_count.saturating_add(1);
    }

    pub fn record_docker_host_failed(&self, name: &str, endpoint: &str, error: &str) {
        let mut guard = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned");
        let entry = guard
            .entry(name.to_string())
            .or_insert_with(|| new_host_status(name, endpoint));
        entry.status = "unreachable".to_string();
        entry.failure_count = entry.failure_count.saturating_add(1);
        entry.reconnect_count = entry.reconnect_count.saturating_add(1);
        entry.last_error_at = Some(now_iso());
        entry.last_error = Some(truncate_error(error));
    }

    pub fn snapshot(&self) -> SystemHealthTelemetrySnapshot {
        let wal_checkpoint = self
            .wal_checkpoint
            .lock()
            .expect("wal_checkpoint mutex poisoned")
            .clone();
        let write_blocks = WriteBlockSnapshot {
            transitions: self.write_blocked_transitions.load(Ordering::Relaxed),
            blocked_events: self.write_blocked_events.load(Ordering::Relaxed),
            last_blocked_at: millis_to_iso(self.last_write_blocked_at_ms.load(Ordering::Relaxed)),
        };
        let docker_hosts = self
            .docker_hosts
            .lock()
            .expect("docker_hosts mutex poisoned")
            .values()
            .cloned()
            .collect();
        SystemHealthTelemetrySnapshot {
            wal_checkpoint,
            write_blocks,
            docker_hosts,
        }
    }
}

fn new_host_status(name: &str, endpoint: &str) -> DockerHostStatus {
    DockerHostStatus {
        name: name.to_string(),
        endpoint: redact_endpoint(endpoint),
        status: "connecting".to_string(),
        container_count: None,
        last_connected_at: None,
        last_event_at: None,
        last_error_at: None,
        last_error: None,
        reconnect_count: 0,
        failure_count: 0,
    }
}

/// Strip any embedded userinfo (`user:pass@`) from a Docker host URL before
/// exposing it in status responses.
pub fn redact_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((scheme, rest)) = trimmed.split_once("://")
        && let Some((authority, tail)) = split_authority(rest)
        && let Some((_, host_port)) = authority.rsplit_once('@')
    {
        return format!("{scheme}://{host_port}{tail}");
    }
    trimmed.to_string()
}

fn split_authority(rest: &str) -> Option<(&str, &str)> {
    match rest.find('/') {
        Some(idx) => Some((&rest[..idx], &rest[idx..])),
        None => Some((rest, "")),
    }
}

fn truncate_error(error: &str) -> String {
    let clean = error.trim().replace('\n', " ");
    const MAX_CHARS: usize = 240;
    if clean.chars().count() <= MAX_CHARS {
        clean
    } else {
        let prefix: String = clean.chars().take(MAX_CHARS - 1).collect();
        format!("{prefix}…")
    }
}

fn now_millis() -> i64 {
    Utc::now().timestamp_millis()
}

fn millis_to_iso(millis: i64) -> Option<String> {
    if millis == 0 {
        return None;
    }
    chrono::DateTime::<Utc>::from_timestamp_millis(millis)
        .map(|ts| ts.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

fn now_iso() -> String {
    millis_to_iso(now_millis()).expect("current UTC timestamp is representable")
}
