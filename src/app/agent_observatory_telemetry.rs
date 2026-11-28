//! Agent Observatory run telemetry read service (spans + metrics).

use serde::Serialize;

use super::agent_observatory::{
    Page, cursor_error, decode, limit, page, resolve_run, snapshot, validate_text,
};
use super::cursor::{CursorDirection, CursorError, filter_fingerprint};
use super::{CortexService, ServiceError, ServiceResult};
use crate::agent_observatory::privacy;
use crate::db::agent_observatory as ao;

const MAX_FILTER_BYTES: usize = 512;

impl CortexService {
    pub async fn observatory_telemetry(
        &self,
        run_key: String,
        query: ao::TelemetryQuery,
        span_cursor: Option<String>,
        metric_cursor: Option<String>,
        span_limit: usize,
        metric_limit: usize,
    ) -> ServiceResult<(Page<ao::ObservatorySpanRow>, Page<ao::ObservatoryMetricRow>)> {
        validate_text(&query.trace_id, "trace_id")?;
        validate_text(&query.metric_name, "metric_name")?;
        if query.since_nano.is_some_and(|v| v < 0)
            || query.until_nano.is_some_and(|v| v < 0)
            || matches!((query.since_nano, query.until_nano), (Some(a), Some(b)) if a > b)
        {
            return Err(ServiceError::InvalidInput("invalid_nano_range".into()));
        }
        if run_key.is_empty() || run_key.len() > MAX_FILTER_BYTES {
            return Err(ServiceError::InvalidInput("invalid_run_key".into()));
        }
        #[derive(Serialize)]
        struct Bound<'a> {
            run_key: &'a str,
            query: &'a ao::TelemetryQuery,
            signal: &'static str,
        }
        let span_fp = filter_fingerprint(&Bound {
            run_key: &run_key,
            query: &query,
            signal: "spans",
        })
        .map_err(cursor_error)?;
        let metric_fp = filter_fingerprint(&Bound {
            run_key: &run_key,
            query: &query,
            signal: "metrics",
        })
        .map_err(cursor_error)?;
        let spans_after = decode(span_cursor.as_deref(), &span_fp, CursorDirection::Desc)?;
        let metrics_after = decode(metric_cursor.as_deref(), &metric_fp, CursorDirection::Desc)?;
        let privacy = self.observatory_config().privacy.clone();
        self.run_db("observatory.telemetry", move |pool| {
            let (run_id, identity) = resolve_run(pool, &run_key)?;
            let span_after = spans_after
                .as_ref()
                .map(|c| c.sort.parse::<i64>().map(|sort| (sort, c.id)))
                .transpose()
                .map_err(|_| anyhow::anyhow!(CursorError::Invalid))?;
            let metric_after = metrics_after
                .as_ref()
                .map(|c| c.sort.parse::<i64>().map(|sort| (sort, c.id)))
                .transpose()
                .map_err(|_| anyhow::anyhow!(CursorError::Invalid))?;
            let snap_spans = snapshot(pool, "otel_spans")?;
            let snap_metrics = snapshot(pool, "otel_metric_points")?;
            let span_high_water = spans_after.as_ref().map_or(snap_spans.2, |c| c.high_water);
            let metric_high_water = metrics_after
                .as_ref()
                .map_or(snap_metrics.2, |c| c.high_water);
            let mut spans = ao::list_observatory_spans(
                pool,
                run_id,
                &identity,
                &query,
                span_after,
                limit(span_limit, 500) + 1,
                span_high_water,
            )?;
            spans
                .iter_mut()
                .for_each(|r| privacy::apply_to_span_row(r, &privacy));
            let mut metrics = ao::list_observatory_metrics(
                pool,
                run_id,
                &identity,
                &query,
                metric_after,
                limit(metric_limit, 500) + 1,
                metric_high_water,
            )?;
            metrics
                .iter_mut()
                .for_each(|r| privacy::apply_to_metric_row(r, &privacy));
            let meta = snapshot(pool, "agent_stream_outbox")?;
            let span_page = page(
                spans,
                span_limit,
                500,
                &span_fp,
                CursorDirection::Desc,
                |row| (row.start_time_unix_nano.to_string(), row.id),
                meta.0.clone(),
                meta.1.clone(),
                span_high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let metric_page = page(
                metrics,
                metric_limit,
                500,
                &metric_fp,
                CursorDirection::Desc,
                |row| (row.time_unix_nano.to_string(), row.id),
                meta.0,
                meta.1,
                metric_high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            Ok((span_page, metric_page))
        })
        .await
    }
}
