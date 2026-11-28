use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::{
    MetricSample, OBSERVATORY_TELEMETRY_LOG_TARGET, ObservatoryApiRoute, ObservatoryErrorCode,
    ObservatorySubsystem, ObservatoryTelemetry, OtlpSignalKind, REQUIRED_METRIC_NAMES,
    RateLimitedErrorGate, TelemetryOutcome, telemetry_target_excluded_from_otlp_self_export,
    validate_metric_series,
};
use crate::web_app::WebBundleMetadata;

fn sample_web_meta() -> WebBundleMetadata {
    WebBundleMetadata {
        embedded: true,
        source_revision: Some("abc1234"),
        aurora_revision: Some("19e87c0000000000000000000000000000000000"),
        next_version: Some("16.2.11"),
        asset_count: 32,
    }
}

#[test]
fn telemetry_fixture_emits_only_allowlisted_low_cardinality_metrics() {
    let telemetry = ObservatoryTelemetry::default();
    telemetry.record_projector_cycle(TelemetryOutcome::Ok, 12, 18);
    telemetry.record_projector_cycle(TelemetryOutcome::Blocked, 0, 3);
    telemetry.record_projector_cycle(TelemetryOutcome::Error, 0, 120);
    telemetry.record_git_reconcile(TelemetryOutcome::Ok, 45);
    telemetry.record_git_reconcile(TelemetryOutcome::Partial, 280);
    telemetry.record_otlp_signal(OtlpSignalKind::Logs, TelemetryOutcome::Ok, 5);
    telemetry.record_otlp_signal(OtlpSignalKind::Traces, TelemetryOutcome::Ok, 4);
    telemetry.record_otlp_signal(OtlpSignalKind::Traces, TelemetryOutcome::Blocked, 1);
    telemetry.record_otlp_signal(OtlpSignalKind::Metrics, TelemetryOutcome::Ok, 9);
    telemetry.record_otlp_signal(OtlpSignalKind::Metrics, TelemetryOutcome::Blocked, 2);
    telemetry.record_stream_frame(false);
    telemetry.record_stream_frame(true);
    telemetry.set_stream_active_clients(3);
    telemetry.record_api_request(ObservatoryApiRoute::RunsList, true, 12);
    telemetry.record_api_request(ObservatoryApiRoute::RunDetail, false, 310);

    let samples = telemetry.export_samples(sample_web_meta());
    validate_metric_series(&samples).expect("emitted samples must satisfy strict allowlist");

    for required in REQUIRED_METRIC_NAMES {
        assert!(
            samples.iter().any(|s| s.name == *required),
            "missing required metric {required}"
        );
    }

    let snap = telemetry.snapshot(sample_web_meta());
    assert_eq!(snap.projector_cycles_ok, 1);
    assert_eq!(snap.projector_cycles_blocked, 1);
    assert_eq!(snap.projector_cycles_error, 1);
    assert_eq!(snap.projector_rows_total, 12);
    assert_eq!(snap.projector_cycle_duration_ms.count, 3);
    assert_eq!(snap.projector_cycle_duration_ms.le_5ms, 1);
    assert_eq!(snap.projector_cycle_duration_ms.le_25ms, 2);
    assert_eq!(snap.projector_cycle_duration_ms.le_250ms, 3);
    assert_eq!(snap.otlp_traces_blocked, 1);
    assert_eq!(snap.otlp_metrics_blocked, 2);
    assert_eq!(snap.stream_frames_ok, 1);
    assert_eq!(snap.stream_frames_reset, 1);
    assert_eq!(snap.stream_active_clients, 3);
    assert_eq!(snap.api_requests_ok, 1);
    assert_eq!(snap.api_requests_error, 1);
    assert_eq!(
        snap.web_aurora_revision.as_deref(),
        Some("19e87c0000000000000000000000000000000000")
    );
}

#[test]
fn allowlist_validator_rejects_raw_session_path_secret_and_missing_counters() {
    let telemetry = ObservatoryTelemetry::default();
    let mut bad = telemetry.export_samples(sample_web_meta());

    // Inject forbidden high-cardinality / sensitive labels and concrete route.
    bad.push(MetricSample {
        name: "cortex_observatory_api_requests_total".into(),
        labels: BTreeMap::from([
            ("subsystem".into(), "api".into()),
            ("run_key".into(), "run-secret-123".into()),
            (
                "route".into(),
                "/api/agent-observatory/runs/run-secret-123".into(),
            ),
            (
                "source_revision".into(),
                "/home/alice/.claude/transcript.jsonl".into(),
            ),
            ("next_version".into(), "sk-live-secret-canary".into()),
        ]),
        value: 1,
    });
    // Drop a required metric to prove missing-counter detection.
    bad.retain(|s| s.name != "cortex_observatory_web_bundle_info");

    let errors = validate_metric_series(&bad).expect_err("validator must catch all violations");
    assert!(
        errors
            .iter()
            .any(|e| e.contains("forbidden high-cardinality/secret label key 'run_key'"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("unallowlisted concrete route"))
    );
    assert!(errors.iter().any(|e| e.contains("path-like label value")));
    assert!(
        errors
            .iter()
            .any(|e| e.contains("secret/identity/session value"))
    );
    assert!(
        errors
            .iter()
            .any(|e| e.contains("missing required metric: cortex_observatory_web_bundle_info"))
    );
}

#[test]
fn rate_limited_error_gate_suppresses_bursts_and_reports_suppressed_count() {
    let gate = RateLimitedErrorGate::new(Duration::from_secs(30));
    let t0 = Instant::now();

    assert_eq!(
        gate.should_emit(
            ObservatorySubsystem::Projector,
            ObservatoryErrorCode::SqliteBusy,
            t0
        ),
        Some(0)
    );
    // Repeated bursts within 30s are suppressed.
    for offset in [1, 5, 29] {
        assert_eq!(
            gate.should_emit(
                ObservatorySubsystem::Projector,
                ObservatoryErrorCode::SqliteBusy,
                t0 + Duration::from_secs(offset)
            ),
            None
        );
    }
    // Distinct (subsystem, code) pair is tracked independently.
    assert_eq!(
        gate.should_emit(
            ObservatorySubsystem::Git,
            ObservatoryErrorCode::GitWatcherOverflow,
            t0 + Duration::from_secs(2)
        ),
        Some(0)
    );
    // Once cooldown expires, gate emits again with exact suppressed count (3).
    assert_eq!(
        gate.should_emit(
            ObservatorySubsystem::Projector,
            ObservatoryErrorCode::SqliteBusy,
            t0 + Duration::from_secs(30)
        ),
        Some(3)
    );
}

#[test]
fn internal_observatory_telemetry_target_is_excluded_from_otlp_self_export() {
    assert!(telemetry_target_excluded_from_otlp_self_export(
        OBSERVATORY_TELEMETRY_LOG_TARGET
    ));
    assert!(!telemetry_target_excluded_from_otlp_self_export(
        "cortex_http"
    ));
}
