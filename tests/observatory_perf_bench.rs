//! AO-103: Deterministic Agent Observatory database and query performance
//! benchmarks + `EXPLAIN QUERY PLAN` index verification.
//!
//! Run the fast index/plan + scaled smoke test in normal CI:
//!   `cargo test --test observatory_perf_bench`
//!
//! Run the full 1M-log / 100k-event / 10k-run / 10k-span / 10k-metric scale
//! benchmark and emit JSON proof output:
//!   `CORTEX_AO103_REPORT_PATH=docs/plans/agent-observatory/proof/ao-103-benchmark.json \
//!     cargo test --test observatory_perf_bench -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use cortex::app::{AgentEventQuery, AgentRunQuery};
use cortex::config::{AgentObservatoryConfig, Config, StorageConfig};
use cortex::runtime::RuntimeCore;
use rusqlite::{Connection, params};
use serde::Serialize;

const RUN_LIST_P95_BUDGET_MS: f64 = 150.0;
const EVENT_PAGE_P95_BUDGET_MS: f64 = 200.0;

#[derive(Debug, Serialize)]
struct BenchmarkReport {
    schema: u32,
    profile: String,
    hardware: HardwareProfile,
    dataset: DatasetCounts,
    budgets_ms: BudgetTargets,
    measurements: Measurements,
    explain_query_plans: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Serialize)]
struct HardwareProfile {
    os: String,
    arch: String,
    logical_cpus: usize,
}

#[derive(Debug, Serialize)]
struct DatasetCounts {
    logs: usize,
    runs: usize,
    events: usize,
    spans: usize,
    metrics: usize,
}

#[derive(Debug, Serialize)]
struct BudgetTargets {
    run_list_p95_ms: f64,
    event_page_p95_ms: f64,
}

#[derive(Debug, Serialize)]
struct LatencyStats {
    iterations: usize,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
}

#[derive(Debug, Serialize)]
struct Measurements {
    seed_ms: u128,
    run_list: LatencyStats,
    event_page: LatencyStats,
}

fn percentile(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let idx = (((sorted_ms.len() as f64) * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted_ms.len() - 1);
    sorted_ms[idx]
}

fn compute_stats(mut samples_ms: Vec<f64>) -> LatencyStats {
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    LatencyStats {
        iterations: samples_ms.len(),
        p50_ms: percentile(&samples_ms, 0.50),
        p95_ms: percentile(&samples_ms, 0.95),
        p99_ms: percentile(&samples_ms, 0.99),
        max_ms: *samples_ms.last().unwrap_or(&0.0),
    }
}

fn explain_plan(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    stmt.query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

fn seed_dataset(db_path: &Path, counts: &DatasetCounts) -> (u128, String) {
    let started = Instant::now();
    let mut conn = Connection::open(db_path).unwrap();
    conn.execute_batch(
        "PRAGMA synchronous = OFF;
         PRAGMA journal_mode = WAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -65536;",
    )
    .unwrap();

    let tx = conn.transaction().unwrap();

    // Disable FTS insert triggers during bulk synthetic seeding if present so
    // we measure pure SQLite table/index query performance deterministically.
    tx.execute(
        "INSERT INTO repositories
         (repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
         VALUES ('repo-bench-1', 'benchhost', '/workspace/bench/.git', '/workspace/bench', 'bench', '2026-11-01T00:00:00.000Z', '2026-11-28T00:00:00.000Z')",
        [],
    )
    .unwrap();
    let repo_id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO repository_worktrees
         (worktree_key, repository_id, hostname, path, git_dir, branch_name, head_sha, dirty, first_seen_at, last_seen_at)
         VALUES ('wt-bench-1', ?1, 'benchhost', '/workspace/bench', '/workspace/bench/.git', 'main', 'cccccccccccccccccccccccccccccccccccccccc', 0, '2026-11-01T00:00:00.000Z', '2026-11-28T00:00:00.000Z')",
        params![repo_id],
    )
    .unwrap();
    let wt_id = tx.last_insert_rowid();

    // Bulk-generate canonical logs (using RECURSIVE CTE, no per-row Rust overhead).
    tx.execute(
        "WITH RECURSIVE seq(n) AS (
             SELECT 1
             UNION ALL
             SELECT n + 1 FROM seq WHERE n < ?1
         )
         INSERT INTO logs (timestamp, hostname, facility, severity, app_name, message, raw, received_at, source_ip)
         SELECT
             printf('2026-11-%02dT%02d:%02d:%02d.000Z', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60),
             'benchhost',
             'daemon',
             'info',
             'bench',
             'synthetic log row ' || n,
             'synthetic log row ' || n,
             printf('2026-11-%02dT%02d:%02d:%02d.000Z', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60),
             '127.0.0.1'
         FROM seq",
        params![counts.logs as i64],
    )
    .unwrap();

    // Bulk-generate agent_runs.
    tx.execute(
        "WITH RECURSIVE seq(n) AS (
             SELECT 1
             UNION ALL
             SELECT n + 1 FROM seq WHERE n < ?1
         )
         INSERT INTO agent_runs
         (run_key, native_session_id, tool, hostname, primary_worktree_id, status, status_reason, status_observed_at, started_at, last_activity_at, event_count, freshness_json, metadata_json)
         SELECT
             'run-bench-' || n,
             'sess-bench-' || n,
             CASE n % 3 WHEN 0 THEN 'claude' WHEN 1 THEN 'codex' ELSE 'gemini' END,
             'benchhost',
             ?2,
             CASE WHEN n % 10 = 0 THEN 'active' ELSE 'completed' END,
             'bench',
             printf('2026-11-%02dT%02d:%02d:%02d.000Z', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60),
             printf('2026-11-%02dT%02d:%02d:%02d.000Z', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60),
             printf('2026-11-%02dT%02d:%02d:%02d.000Z', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60),
             10,
             '{}',
             '{}'
         FROM seq",
        params![counts.runs as i64, wt_id],
    )
    .unwrap();

    let hot_run_id: i64 = tx
        .query_row(
            "SELECT id FROM agent_runs WHERE run_key = 'run-bench-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    // Bulk-generate agent_run_events distributed across runs, with a heavy
    // concentration on `run-bench-1` (hot run with many pages).
    tx.execute(
        "WITH RECURSIVE seq(n) AS (
             SELECT 1
             UNION ALL
             SELECT n + 1 FROM seq WHERE n < ?1
         )
         INSERT INTO agent_run_events
         (event_key, run_id, worktree_id, observed_at, ingested_at, event_kind, source_kind, source_id, title, summary, payload_json)
         SELECT
             'evt-bench-' || n,
             CASE WHEN n <= ?2 THEN ?3 ELSE ((n % ?4) + 1) END,
             ?5,
             printf('2026-11-%02dT%02d:%02d:%02d.%03dZ', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60, n % 1000),
             printf('2026-11-%02dT%02d:%02d:%02d.%03dZ', 1 + (n % 27), (n / 3600) % 24, (n / 60) % 60, n % 60, n % 1000),
             'transcript',
             'logs',
             CAST(n AS TEXT),
             'step ' || n,
             'summary ' || n,
             '{}'
         FROM seq",
        params![
            counts.events as i64,
            (counts.events / 5).max(500) as i64,
            hot_run_id,
            counts.runs as i64,
            wt_id,
        ],
    )
    .unwrap();

    // Bulk-generate otel_spans.
    tx.execute(
        "WITH RECURSIVE seq(n) AS (
             SELECT 1
             UNION ALL
             SELECT n + 1 FROM seq WHERE n < ?1
         )
         INSERT INTO otel_spans
         (trace_id, span_id, span_name, span_kind, start_time_unix_nano, end_time_unix_nano, duration_nano, status_code, run_id, attributes_json, resource_json, events_json, links_json, received_at)
         SELECT
             printf('%032x', n),
             printf('%016x', n),
             'agent.step',
             1,
             1700000000000000000 + (n * 1000),
             1700000000000001000 + (n * 1000),
             1000,
             1,
             CASE WHEN n <= 500 THEN ?2 ELSE ((n % ?3) + 1) END,
             '{}',
             '{}',
             '[]',
             '[]',
             '2026-11-28T00:00:00.000Z'
         FROM seq",
        params![counts.spans as i64, hot_run_id, counts.runs as i64],
    )
    .unwrap();

    // Bulk-generate otel_metric_points.
    tx.execute(
        "WITH RECURSIVE seq(n) AS (
             SELECT 1
             UNION ALL
             SELECT n + 1 FROM seq WHERE n < ?1
         )
         INSERT INTO otel_metric_points
         (point_key, metric_name, instrument_kind, unit, time_unix_nano, run_id, attributes_json, resource_json, value_json, received_at)
         SELECT
             'mp-bench-' || n,
             'gen_ai.client.token.usage',
             'sum',
             'tokens',
             1700000000000000000 + (n * 1000),
             CASE WHEN n <= 500 THEN ?2 ELSE ((n % ?3) + 1) END,
             '{}',
             '{}',
             '{\"as_double\":42.0}',
             '2026-11-28T00:00:00.000Z'
         FROM seq",
        params![counts.metrics as i64, hot_run_id, counts.runs as i64],
    )
    .unwrap();

    tx.commit().unwrap();
    conn.execute_batch("ANALYZE; PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    (started.elapsed().as_millis(), "run-bench-1".to_string())
}

#[allow(clippy::field_reassign_with_default)]
async fn run_benchmark(profile: &str, counts: DatasetCounts, iterations: usize) -> BenchmarkReport {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(format!("ao103-{profile}.db"));
    let mut config = Config::default();
    config.storage = StorageConfig {
        db_path: db_path.clone(),
        pool_size: 4,
        max_db_size_mb: 0,
        recovery_db_size_mb: 0,
        min_free_disk_mb: 0,
        recovery_free_disk_mb: 0,
        ..StorageConfig::default()
    };
    config.agent_observatory = AgentObservatoryConfig {
        enabled: true,
        ..AgentObservatoryConfig::default()
    };

    // Initialize schema through Cortex's real migration path first.
    let init_runtime = RuntimeCore::query_only(config.clone()).await.unwrap();
    drop(init_runtime);

    let (seed_ms, hot_run_key) = seed_dataset(&db_path, &counts);

    // Collect EXPLAIN QUERY PLAN for every hot Observatory query.
    let conn = Connection::open(&db_path).unwrap();
    let mut plans = BTreeMap::new();
    let plan_queries = [
        (
            "agent_runs_list",
            "SELECT id, run_key, last_activity_at FROM agent_runs ORDER BY last_activity_at DESC, id DESC LIMIT 50",
        ),
        (
            "agent_runs_by_status",
            "SELECT id, run_key, last_activity_at FROM agent_runs WHERE status = 'active' ORDER BY last_activity_at DESC, id DESC LIMIT 50",
        ),
        (
            "agent_run_events_page",
            "SELECT id, event_key, observed_at FROM agent_run_events WHERE run_id = 1 ORDER BY observed_at DESC, id DESC LIMIT 100",
        ),
        (
            "otel_spans_by_run",
            "SELECT id, trace_id, span_id FROM otel_spans WHERE run_id = 1 ORDER BY start_time_unix_nano DESC, id DESC LIMIT 100",
        ),
        (
            "otel_metrics_by_run",
            "SELECT id, point_key FROM otel_metric_points WHERE run_id = 1 ORDER BY time_unix_nano DESC, id DESC LIMIT 100",
        ),
    ];
    for (name, sql) in plan_queries {
        let plan = explain_plan(&conn, sql);
        assert!(
            plan.iter().any(|line| line.contains("USING INDEX")),
            "query '{name}' must use an index, got plan: {plan:?}"
        );
        plans.insert(name.to_string(), plan);
    }
    drop(conn);

    // Measure live CortexService query latencies.
    let runtime = RuntimeCore::query_only(config).await.unwrap();
    let service = runtime.service();

    // Warmup pass.
    let warm_runs = service
        .observatory_runs(AgentRunQuery::default(), None, 50)
        .await
        .unwrap();
    assert_eq!(warm_runs.items.len(), 50);
    let warm_events = service
        .observatory_events(
            hot_run_key.clone(),
            AgentEventQuery::default(),
            None,
            100,
            false,
        )
        .await
        .unwrap();
    assert_eq!(warm_events.items.len(), 100);

    let mut run_list_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t0 = Instant::now();
        let page = service
            .observatory_runs(AgentRunQuery::default(), None, 50)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 50);
        run_list_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let mut event_page_samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let t0 = Instant::now();
        let page = service
            .observatory_events(
                hot_run_key.clone(),
                AgentEventQuery::default(),
                None,
                100,
                false,
            )
            .await
            .unwrap();
        assert_eq!(page.items.len(), 100);
        event_page_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let run_list = compute_stats(run_list_samples);
    let event_page = compute_stats(event_page_samples);

    let report = BenchmarkReport {
        schema: 1,
        profile: profile.to_string(),
        hardware: HardwareProfile {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            logical_cpus: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
        },
        dataset: counts,
        budgets_ms: BudgetTargets {
            run_list_p95_ms: RUN_LIST_P95_BUDGET_MS,
            event_page_p95_ms: EVENT_PAGE_P95_BUDGET_MS,
        },
        measurements: Measurements {
            seed_ms,
            run_list,
            event_page,
        },
        explain_query_plans: plans,
    };

    assert!(
        report.measurements.run_list.p95_ms < RUN_LIST_P95_BUDGET_MS,
        "run list p95 {:.2}ms exceeded {:.2}ms budget",
        report.measurements.run_list.p95_ms,
        RUN_LIST_P95_BUDGET_MS
    );
    assert!(
        report.measurements.event_page.p95_ms < EVENT_PAGE_P95_BUDGET_MS,
        "event page p95 {:.2}ms exceeded {:.2}ms budget",
        report.measurements.event_page.p95_ms,
        EVENT_PAGE_P95_BUDGET_MS
    );

    if let Ok(path) = std::env::var("CORTEX_AO103_REPORT_PATH")
        && !path.trim().is_empty()
    {
        let json = serde_json::to_string_pretty(&report).unwrap();
        std::fs::write(&path, format!("{json}\n")).unwrap();
    }

    report
}

#[tokio::test]
async fn observatory_hot_query_plans_and_scaled_budget_smoke() {
    let report = run_benchmark(
        "ci_smoke",
        DatasetCounts {
            logs: 5_000,
            runs: 1_000,
            events: 10_000,
            spans: 1_000,
            metrics: 1_000,
        },
        20,
    )
    .await;
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}

#[tokio::test]
#[ignore = "full 1M-log / 100k-event / 10k-run / 10k-span / 10k-metric benchmark (AO-103)"]
async fn observatory_full_scale_1m_benchmark() {
    let report = run_benchmark(
        "full_scale_1m",
        DatasetCounts {
            logs: 1_000_000,
            runs: 10_000,
            events: 100_000,
            spans: 10_000,
            metrics: 10_000,
        },
        30,
    )
    .await;
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
