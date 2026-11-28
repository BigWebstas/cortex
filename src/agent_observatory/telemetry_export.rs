//! Metric-series export and low-cardinality allowlist validation for
//! [`super::ObservatoryTelemetry`] (AO-101).

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use crate::web_app::WebBundleMetadata;

use super::{LatencyHistogramSnapshot, MetricSample, ObservatoryApiRoute, ObservatoryTelemetry};

/// Complete allowlist of exported Agent Observatory internal metric names.
pub const REQUIRED_METRIC_NAMES: &[&str] = &[
    "cortex_observatory_projector_cycles_total",
    "cortex_observatory_projector_rows_total",
    "cortex_observatory_projector_cycle_duration_ms",
    "cortex_observatory_git_reconciles_total",
    "cortex_observatory_git_reconcile_duration_ms",
    "cortex_observatory_otlp_requests_total",
    "cortex_observatory_stream_frames_total",
    "cortex_observatory_stream_active_clients",
    "cortex_observatory_api_requests_total",
    "cortex_observatory_api_duration_ms",
    "cortex_observatory_web_bundle_info",
];

/// Complete allowlist of permitted metric label keys.
pub const ALLOWED_DIMENSION_KEYS: &[&str] = &[
    "subsystem",
    "signal",
    "outcome",
    "route",
    "embedded",
    "source_revision",
    "aurora_revision",
    "next_version",
    "le",
];

/// Explicitly forbidden high-cardinality or sensitive label keys.
pub const FORBIDDEN_DIMENSION_KEYS: &[&str] = &[
    "run_id",
    "run_key",
    "session_id",
    "ai_session_id",
    "native_session_id",
    "path",
    "file_path",
    "transcript_path",
    "worktree_path",
    "repo_path",
    "token",
    "secret",
    "authorization",
    "password",
    "email",
    "user",
    "prompt",
    "command",
];

const ALLOWED_ROUTE_TEMPLATES: &[&str] = &[
    "/api/agent-observatory/runs",
    "/api/agent-observatory/runs/{run_key}",
    "/api/agent-observatory/runs/{run_key}/events",
    "/api/agent-observatory/runs/{run_key}/telemetry",
    "/api/agent-observatory/repositories",
    "/api/agent-observatory/status",
    "/api/agent-observatory/stream",
    "/api/agent-observatory/ops",
];

impl ObservatoryTelemetry {
    /// Export all bounded metric samples with allowlisted low-cardinality labels.
    pub fn export_samples(&self, web: WebBundleMetadata) -> Vec<MetricSample> {
        let mut out = Vec::new();
        let push = |out: &mut Vec<MetricSample>, name: &str, labels: &[(&str, &str)], value| {
            let map = labels
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            out.push(MetricSample {
                name: name.to_string(),
                labels: map,
                value,
            });
        };

        push(
            &mut out,
            "cortex_observatory_projector_cycles_total",
            &[("subsystem", "projector"), ("outcome", "ok")],
            self.projector_cycles_ok.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_projector_cycles_total",
            &[("subsystem", "projector"), ("outcome", "blocked")],
            self.projector_cycles_blocked.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_projector_cycles_total",
            &[("subsystem", "projector"), ("outcome", "error")],
            self.projector_cycles_error.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_projector_rows_total",
            &[("subsystem", "projector")],
            self.projector_rows_total.load(Ordering::Relaxed),
        );
        push_histogram(
            &mut out,
            "cortex_observatory_projector_cycle_duration_ms",
            "projector",
            &self.projector_duration.snapshot(),
        );

        push(
            &mut out,
            "cortex_observatory_git_reconciles_total",
            &[("subsystem", "git"), ("outcome", "ok")],
            self.git_reconciles_ok.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_git_reconciles_total",
            &[("subsystem", "git"), ("outcome", "partial")],
            self.git_reconciles_warning.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_git_reconciles_total",
            &[("subsystem", "git"), ("outcome", "error")],
            self.git_reconciles_error.load(Ordering::Relaxed),
        );
        push_histogram(
            &mut out,
            "cortex_observatory_git_reconcile_duration_ms",
            "git",
            &self.git_duration.snapshot(),
        );

        for (signal, outcome, value) in [
            ("logs", "ok", self.otlp_logs_ok.load(Ordering::Relaxed)),
            ("traces", "ok", self.otlp_traces_ok.load(Ordering::Relaxed)),
            (
                "traces",
                "blocked",
                self.otlp_traces_blocked.load(Ordering::Relaxed),
            ),
            (
                "metrics",
                "ok",
                self.otlp_metrics_ok.load(Ordering::Relaxed),
            ),
            (
                "metrics",
                "blocked",
                self.otlp_metrics_blocked.load(Ordering::Relaxed),
            ),
            ("logs", "error", self.otlp_errors.load(Ordering::Relaxed)),
        ] {
            push(
                &mut out,
                "cortex_observatory_otlp_requests_total",
                &[
                    ("subsystem", "otlp"),
                    ("signal", signal),
                    ("outcome", outcome),
                ],
                value,
            );
        }

        push(
            &mut out,
            "cortex_observatory_stream_frames_total",
            &[("subsystem", "stream"), ("outcome", "ok")],
            self.stream_frames_ok.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_stream_frames_total",
            &[("subsystem", "stream"), ("outcome", "reset")],
            self.stream_frames_reset.load(Ordering::Relaxed),
        );
        push(
            &mut out,
            "cortex_observatory_stream_active_clients",
            &[("subsystem", "stream")],
            u64::try_from(self.stream_active_clients.load(Ordering::Relaxed)).unwrap_or(u64::MAX),
        );

        for route in ObservatoryApiRoute::ALL {
            let idx = *route as usize;
            push(
                &mut out,
                "cortex_observatory_api_requests_total",
                &[
                    ("subsystem", "api"),
                    ("route", route.template()),
                    ("outcome", "ok"),
                ],
                self.api_requests_ok[idx].load(Ordering::Relaxed),
            );
            push(
                &mut out,
                "cortex_observatory_api_requests_total",
                &[
                    ("subsystem", "api"),
                    ("route", route.template()),
                    ("outcome", "error"),
                ],
                self.api_requests_error[idx].load(Ordering::Relaxed),
            );
        }
        push_histogram(
            &mut out,
            "cortex_observatory_api_duration_ms",
            "api",
            &self.api_duration.snapshot(),
        );

        push(
            &mut out,
            "cortex_observatory_web_bundle_info",
            &[
                ("subsystem", "web"),
                ("embedded", if web.embedded { "true" } else { "false" }),
                ("source_revision", web.source_revision.unwrap_or("none")),
                ("aurora_revision", web.aurora_revision.unwrap_or("none")),
                ("next_version", web.next_version.unwrap_or("none")),
            ],
            1,
        );
        out
    }
}

fn push_histogram(
    out: &mut Vec<MetricSample>,
    name: &str,
    subsystem: &str,
    snap: &LatencyHistogramSnapshot,
) {
    for (le, value) in [
        ("5", snap.le_5ms),
        ("25", snap.le_25ms),
        ("100", snap.le_100ms),
        ("250", snap.le_250ms),
        ("1000", snap.le_1000ms),
        ("+Inf", snap.le_inf),
    ] {
        out.push(MetricSample {
            name: name.to_string(),
            labels: BTreeMap::from([
                ("subsystem".to_string(), subsystem.to_string()),
                ("le".to_string(), le.to_string()),
            ]),
            value,
        });
    }
}

/// True when `target` is excluded from Cortex's opt-in OTLP self-export layer
/// (`src/logging.rs::init_server`, which only exports `cortex_http` spans).
pub fn telemetry_target_excluded_from_otlp_self_export(target: &str) -> bool {
    target != "cortex_http"
}

/// Validate a batch of emitted metric samples against the static metric-name
/// allowlist, dimension allowlist, forbidden high-cardinality/secret keys, and
/// value safety rules.
pub fn validate_metric_series(samples: &[MetricSample]) -> Result<(), Vec<String>> {
    let mut violations = Vec::new();
    let mut seen_names = std::collections::BTreeSet::new();

    for sample in samples {
        seen_names.insert(sample.name.as_str());
        if !REQUIRED_METRIC_NAMES.contains(&sample.name.as_str()) {
            violations.push(format!("unallowlisted metric name: {}", sample.name));
        }
        for (key, value) in &sample.labels {
            let lower_key = key.to_ascii_lowercase();
            if FORBIDDEN_DIMENSION_KEYS.contains(&lower_key.as_str()) {
                violations.push(format!(
                    "forbidden high-cardinality/secret label key '{key}' on {}",
                    sample.name
                ));
            } else if !ALLOWED_DIMENSION_KEYS.contains(&key.as_str()) {
                violations.push(format!(
                    "unallowlisted label key '{key}' on {}",
                    sample.name
                ));
            }
            if key == "route" && !ALLOWED_ROUTE_TEMPLATES.contains(&value.as_str()) {
                violations.push(format!(
                    "unallowlisted concrete route label '{value}' on {}",
                    sample.name
                ));
            }
            if key != "route" && (value.contains('/') || value.contains('\\')) {
                violations.push(format!(
                    "path-like label value '{value}' for key '{key}' on {}",
                    sample.name
                ));
            }
            let lower_val = value.to_ascii_lowercase();
            if lower_val.contains("bearer ")
                || lower_val.starts_with("sk-")
                || lower_val.starts_with("ghp_")
                || lower_val.contains('@')
                || lower_val.starts_with("sess-")
                || lower_val.starts_with("run-")
            {
                violations.push(format!(
                    "secret/identity/session value '{value}' for key '{key}' on {}",
                    sample.name
                ));
            }
        }
    }

    for required in REQUIRED_METRIC_NAMES {
        if !seen_names.contains(required) {
            violations.push(format!("missing required metric: {required}"));
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}
