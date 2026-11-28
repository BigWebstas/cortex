//! Bounded, low-cardinality internal metrics and rate-limited structured error
//! gating for Agent Observatory (AO-101).
//!
//! All dimensions are statically bounded enums or build-time asset metadata so
//! run keys, session IDs, filesystem paths, and secrets can never enter metric
//! labels. Structured error logs use target [`OBSERVATORY_TELEMETRY_LOG_TARGET`],
//! which is distinct from `"cortex_http"` so Cortex's opt-in OTLP self-tracer
//! (`src/logging.rs`) cannot recursively ingest observatory telemetry.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::web_app::WebBundleMetadata;

#[path = "telemetry_export.rs"]
mod export;

pub use export::{
    ALLOWED_DIMENSION_KEYS, FORBIDDEN_DIMENSION_KEYS, REQUIRED_METRIC_NAMES,
    telemetry_target_excluded_from_otlp_self_export, validate_metric_series,
};

/// Structured tracing target for Agent Observatory internal telemetry logs.
/// Must never equal `"cortex_http"` (the sole target exported by
/// `crate::logging::init_server`).
pub const OBSERVATORY_TELEMETRY_LOG_TARGET: &str = "cortex_observatory_telemetry";

/// Default cooldown window for rate-limited structured error logs per
/// `(subsystem, error_code)` pair.
pub const DEFAULT_ERROR_LOG_COOLDOWN: Duration = Duration::from_secs(30);

/// Fixed upper bounds (milliseconds) for bounded latency histograms.
pub const LATENCY_BUCKET_BOUNDS_MS: [u64; 5] = [5, 25, 100, 250, 1_000];

/// Bounded subsystem enum for rate-limited error logging and metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservatorySubsystem {
    Projector,
    Git,
    Otlp,
    Stream,
    Api,
    Web,
}

impl ObservatorySubsystem {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Projector => "projector",
            Self::Git => "git",
            Self::Otlp => "otlp",
            Self::Stream => "stream",
            Self::Api => "api",
            Self::Web => "web",
        }
    }
}

/// Bounded error-code enum for rate-limited structured error logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservatoryErrorCode {
    SqliteBusy,
    StorageBudgetBlocked,
    GitCommandFailed,
    GitWatcherOverflow,
    OtlpDecodeFailed,
    OtlpPersistenceFailed,
    StreamSubscriberLagged,
    ApiInternalError,
}

/// Bounded OTLP signal enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtlpSignalKind {
    Logs,
    Traces,
    Metrics,
}

/// Bounded outcome enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryOutcome {
    Ok,
    Partial,
    Blocked,
    Error,
}

/// Static route templates only — concrete run keys and IDs are never allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservatoryApiRoute {
    RunsList,
    RunDetail,
    RunEvents,
    RunTelemetry,
    RepositoriesList,
    Status,
    Stream,
    AdminOps,
}

impl ObservatoryApiRoute {
    pub const fn template(self) -> &'static str {
        match self {
            Self::RunsList => "/api/agent-observatory/runs",
            Self::RunDetail => "/api/agent-observatory/runs/{run_key}",
            Self::RunEvents => "/api/agent-observatory/runs/{run_key}/events",
            Self::RunTelemetry => "/api/agent-observatory/runs/{run_key}/telemetry",
            Self::RepositoriesList => "/api/agent-observatory/repositories",
            Self::Status => "/api/agent-observatory/status",
            Self::Stream => "/api/agent-observatory/stream",
            Self::AdminOps => "/api/agent-observatory/ops",
        }
    }

    pub const ALL: &'static [Self] = &[
        Self::RunsList,
        Self::RunDetail,
        Self::RunEvents,
        Self::RunTelemetry,
        Self::RepositoriesList,
        Self::Status,
        Self::Stream,
        Self::AdminOps,
    ];
}

/// Fixed 6-bucket atomic latency histogram (`<=5`, `<=25`, `<=100`, `<=250`,
/// `<=1000`, `+Inf` ms). O(1) memory, lock-free updates.
#[derive(Debug, Default)]
pub struct LatencyHistogram {
    buckets: [AtomicU64; 6],
    sum_ms: AtomicU64,
    count: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LatencyHistogramSnapshot {
    pub le_5ms: u64,
    pub le_25ms: u64,
    pub le_100ms: u64,
    pub le_250ms: u64,
    pub le_1000ms: u64,
    pub le_inf: u64,
    pub sum_ms: u64,
    pub count: u64,
}

impl LatencyHistogram {
    pub fn observe(&self, duration_ms: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_ms.fetch_add(duration_ms, Ordering::Relaxed);
        for (idx, bound) in LATENCY_BUCKET_BOUNDS_MS.iter().enumerate() {
            if duration_ms <= *bound {
                self.buckets[idx].fetch_add(1, Ordering::Relaxed);
            }
        }
        self.buckets[5].fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> LatencyHistogramSnapshot {
        LatencyHistogramSnapshot {
            le_5ms: self.buckets[0].load(Ordering::Relaxed),
            le_25ms: self.buckets[1].load(Ordering::Relaxed),
            le_100ms: self.buckets[2].load(Ordering::Relaxed),
            le_250ms: self.buckets[3].load(Ordering::Relaxed),
            le_1000ms: self.buckets[4].load(Ordering::Relaxed),
            le_inf: self.buckets[5].load(Ordering::Relaxed),
            sum_ms: self.sum_ms.load(Ordering::Relaxed),
            count: self.count.load(Ordering::Relaxed),
        }
    }
}

/// Rate limiter for structured internal errors keyed strictly by bounded
/// `(ObservatorySubsystem, ObservatoryErrorCode)` pairs.
#[derive(Debug)]
pub struct RateLimitedErrorGate {
    cooldown: Duration,
    state: Mutex<BTreeMap<(ObservatorySubsystem, ObservatoryErrorCode), (Instant, u64)>>,
}

impl Default for RateLimitedErrorGate {
    fn default() -> Self {
        Self::new(DEFAULT_ERROR_LOG_COOLDOWN)
    }
}

impl RateLimitedErrorGate {
    pub fn new(cooldown: Duration) -> Self {
        Self {
            cooldown,
            state: Mutex::new(BTreeMap::new()),
        }
    }

    /// Returns `Some(suppressed_count)` when a structured error log should be
    /// emitted, or `None` when suppressed inside the cooldown window.
    pub fn should_emit(
        &self,
        subsystem: ObservatorySubsystem,
        code: ObservatoryErrorCode,
        now: Instant,
    ) -> Option<u64> {
        let mut guard = self.state.lock().expect("error gate mutex poisoned");
        match guard.get_mut(&(subsystem, code)) {
            Some((last_emitted, suppressed)) => {
                if now.saturating_duration_since(*last_emitted) >= self.cooldown {
                    let prior_suppressed = *suppressed;
                    *last_emitted = now;
                    *suppressed = 0;
                    Some(prior_suppressed)
                } else {
                    *suppressed = suppressed.saturating_add(1);
                    None
                }
            }
            None => {
                guard.insert((subsystem, code), (now, 0));
                Some(0)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MetricSample {
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub value: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObservatoryTelemetrySnapshot {
    pub projector_cycles_ok: u64,
    pub projector_cycles_blocked: u64,
    pub projector_cycles_error: u64,
    pub projector_rows_total: u64,
    pub projector_cycle_duration_ms: LatencyHistogramSnapshot,
    pub git_reconciles_ok: u64,
    pub git_reconciles_warning: u64,
    pub git_reconciles_error: u64,
    pub git_reconcile_duration_ms: LatencyHistogramSnapshot,
    pub otlp_logs_ok: u64,
    pub otlp_traces_ok: u64,
    pub otlp_traces_blocked: u64,
    pub otlp_metrics_ok: u64,
    pub otlp_metrics_blocked: u64,
    pub otlp_errors: u64,
    pub stream_frames_ok: u64,
    pub stream_frames_reset: u64,
    pub stream_active_clients: usize,
    pub api_requests_ok: u64,
    pub api_requests_error: u64,
    pub api_duration_ms: LatencyHistogramSnapshot,
    pub web_embedded: bool,
    pub web_source_revision: Option<String>,
    pub web_aurora_revision: Option<String>,
    pub web_next_version: Option<String>,
}

/// Process-wide bounded Agent Observatory internal telemetry registry.
#[derive(Debug, Default)]
pub struct ObservatoryTelemetry {
    pub(super) projector_cycles_ok: AtomicU64,
    pub(super) projector_cycles_blocked: AtomicU64,
    pub(super) projector_cycles_error: AtomicU64,
    pub(super) projector_rows_total: AtomicU64,
    pub(super) projector_duration: LatencyHistogram,
    pub(super) git_reconciles_ok: AtomicU64,
    pub(super) git_reconciles_warning: AtomicU64,
    pub(super) git_reconciles_error: AtomicU64,
    pub(super) git_duration: LatencyHistogram,
    pub(super) otlp_logs_ok: AtomicU64,
    pub(super) otlp_traces_ok: AtomicU64,
    pub(super) otlp_traces_blocked: AtomicU64,
    pub(super) otlp_metrics_ok: AtomicU64,
    pub(super) otlp_metrics_blocked: AtomicU64,
    pub(super) otlp_errors: AtomicU64,
    pub(super) stream_frames_ok: AtomicU64,
    pub(super) stream_frames_reset: AtomicU64,
    pub(super) stream_active_clients: AtomicUsize,
    pub(super) api_requests_ok: [AtomicU64; 8],
    pub(super) api_requests_error: [AtomicU64; 8],
    pub(super) api_duration: LatencyHistogram,
    error_gate: RateLimitedErrorGate,
}

impl ObservatoryTelemetry {
    pub fn record_projector_cycle(&self, outcome: TelemetryOutcome, rows: u64, duration_ms: u64) {
        match outcome {
            TelemetryOutcome::Ok | TelemetryOutcome::Partial => {
                self.projector_cycles_ok.fetch_add(1, Ordering::Relaxed);
            }
            TelemetryOutcome::Blocked => {
                self.projector_cycles_blocked
                    .fetch_add(1, Ordering::Relaxed);
            }
            TelemetryOutcome::Error => {
                self.projector_cycles_error.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.projector_rows_total.fetch_add(rows, Ordering::Relaxed);
        self.projector_duration.observe(duration_ms);
    }

    pub fn record_git_reconcile(&self, outcome: TelemetryOutcome, duration_ms: u64) {
        match outcome {
            TelemetryOutcome::Ok => self.git_reconciles_ok.fetch_add(1, Ordering::Relaxed),
            TelemetryOutcome::Partial | TelemetryOutcome::Blocked => {
                self.git_reconciles_warning.fetch_add(1, Ordering::Relaxed)
            }
            TelemetryOutcome::Error => self.git_reconciles_error.fetch_add(1, Ordering::Relaxed),
        };
        self.git_duration.observe(duration_ms);
    }

    pub fn record_otlp_signal(
        &self,
        signal: OtlpSignalKind,
        outcome: TelemetryOutcome,
        count: u64,
    ) {
        match (signal, outcome) {
            (OtlpSignalKind::Logs, TelemetryOutcome::Ok | TelemetryOutcome::Partial) => {
                self.otlp_logs_ok.fetch_add(count, Ordering::Relaxed);
            }
            (OtlpSignalKind::Traces, TelemetryOutcome::Ok | TelemetryOutcome::Partial) => {
                self.otlp_traces_ok.fetch_add(count, Ordering::Relaxed);
            }
            (OtlpSignalKind::Traces, TelemetryOutcome::Blocked) => {
                self.otlp_traces_blocked.fetch_add(count, Ordering::Relaxed);
            }
            (OtlpSignalKind::Metrics, TelemetryOutcome::Ok | TelemetryOutcome::Partial) => {
                self.otlp_metrics_ok.fetch_add(count, Ordering::Relaxed);
            }
            (OtlpSignalKind::Metrics, TelemetryOutcome::Blocked) => {
                self.otlp_metrics_blocked
                    .fetch_add(count, Ordering::Relaxed);
            }
            (_, TelemetryOutcome::Error) | (OtlpSignalKind::Logs, TelemetryOutcome::Blocked) => {
                self.otlp_errors.fetch_add(count, Ordering::Relaxed);
            }
        }
    }

    pub fn record_stream_frame(&self, is_reset: bool) {
        if is_reset {
            self.stream_frames_reset.fetch_add(1, Ordering::Relaxed);
        } else {
            self.stream_frames_ok.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn set_stream_active_clients(&self, active: usize) {
        self.stream_active_clients.store(active, Ordering::Relaxed);
    }

    pub fn record_api_request(&self, route: ObservatoryApiRoute, ok: bool, duration_ms: u64) {
        let idx = route as usize;
        if ok {
            self.api_requests_ok[idx].fetch_add(1, Ordering::Relaxed);
        } else {
            self.api_requests_error[idx].fetch_add(1, Ordering::Relaxed);
        }
        self.api_duration.observe(duration_ms);
    }

    /// Gate a structured internal error log by `(subsystem, code)` cooldown.
    pub fn should_log_error(
        &self,
        subsystem: ObservatorySubsystem,
        code: ObservatoryErrorCode,
        now: Instant,
    ) -> Option<u64> {
        self.error_gate.should_emit(subsystem, code, now)
    }

    pub fn snapshot(&self, web: WebBundleMetadata) -> ObservatoryTelemetrySnapshot {
        let api_requests_ok = self
            .api_requests_ok
            .iter()
            .map(|c| c.load(Ordering::Relaxed))
            .sum();
        let api_requests_error = self
            .api_requests_error
            .iter()
            .map(|c| c.load(Ordering::Relaxed))
            .sum();
        ObservatoryTelemetrySnapshot {
            projector_cycles_ok: self.projector_cycles_ok.load(Ordering::Relaxed),
            projector_cycles_blocked: self.projector_cycles_blocked.load(Ordering::Relaxed),
            projector_cycles_error: self.projector_cycles_error.load(Ordering::Relaxed),
            projector_rows_total: self.projector_rows_total.load(Ordering::Relaxed),
            projector_cycle_duration_ms: self.projector_duration.snapshot(),
            git_reconciles_ok: self.git_reconciles_ok.load(Ordering::Relaxed),
            git_reconciles_warning: self.git_reconciles_warning.load(Ordering::Relaxed),
            git_reconciles_error: self.git_reconciles_error.load(Ordering::Relaxed),
            git_reconcile_duration_ms: self.git_duration.snapshot(),
            otlp_logs_ok: self.otlp_logs_ok.load(Ordering::Relaxed),
            otlp_traces_ok: self.otlp_traces_ok.load(Ordering::Relaxed),
            otlp_traces_blocked: self.otlp_traces_blocked.load(Ordering::Relaxed),
            otlp_metrics_ok: self.otlp_metrics_ok.load(Ordering::Relaxed),
            otlp_metrics_blocked: self.otlp_metrics_blocked.load(Ordering::Relaxed),
            otlp_errors: self.otlp_errors.load(Ordering::Relaxed),
            stream_frames_ok: self.stream_frames_ok.load(Ordering::Relaxed),
            stream_frames_reset: self.stream_frames_reset.load(Ordering::Relaxed),
            stream_active_clients: self.stream_active_clients.load(Ordering::Relaxed),
            api_requests_ok,
            api_requests_error,
            api_duration_ms: self.api_duration.snapshot(),
            web_embedded: web.embedded,
            web_source_revision: web.source_revision.map(str::to_owned),
            web_aurora_revision: web.aurora_revision.map(str::to_owned),
            web_next_version: web.next_version.map(str::to_owned),
        }
    }
}

#[cfg(test)]
#[path = "telemetry_tests.rs"]
mod tests;
