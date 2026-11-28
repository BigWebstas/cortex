---
title: "Agent Observatory Deployment, Upgrade, Rollback, and Recovery Runbook"
created: 2026-11-28
updated: 2026-11-28
---

# Agent Observatory Deployment, Upgrade, Rollback, and Recovery Runbook

This runbook covers production rollout, schema upgrade, bounded backfill, OTLP
producer enablement, browser verification, non-destructive disable/rollback,
WAL-safe backup/restore, and projector recovery for Agent Observatory.

> **Safety rule:** Never run a destructive SQL, file-replacement, or database
> restore command without an explicit target path, a verified WAL-safe backup,
> and a post-step integrity check (`PRAGMA integrity_check` and
> `PRAGMA foreign_key_check`).

---

## 1. Pre-flight and WAL-safe pre-upgrade backup

Before upgrading an existing Cortex database (schema 43 or newer):

1. Check current runtime and database health:
   ```bash
   cortex doctor
   cortex db status --json
   ```
2. Take a WAL-safe online snapshot to an explicit target path (never copy a live
   `.db` file directly while `cortex serve mcp` is running):
   ```bash
   cortex db backup /var/backups/cortex/pre-observatory-$(date -u +%Y%m%dT%H%M%SZ).db
   ```
3. Verify the snapshot independently:
   ```bash
   sqlite3 /var/backups/cortex/pre-observatory-*.db "PRAGMA integrity_check; PRAGMA foreign_key_check;"
   ```
   Expected output: `ok` (and zero foreign-key rows). If `integrity_check` does
   not return `ok`, **stop** and resolve database corruption before upgrading.

---

## 2. Schema upgrade (additive migrations)

Agent Observatory migrations are strictly additive and idempotent
(`INSERT OR IGNORE INTO schema_migrations`).

1. Deploy the new `cortex` binary or container image with
   `[agent_observatory].enabled = false` first if you want to separate schema
   migration from worker startup.
2. Start `cortex serve mcp` and watch startup logs for migration completion:
   ```bash
   curl -sf http://127.0.0.1:3100/health | jq .
   cortex db status --json
   ```
3. Expected result:
   - Schema upgrades cleanly to the current version (63, incorporating additive
     Agent Observatory migrations 44–54) without rewriting existing `logs`.
   - `PRAGMA integrity_check` returns `ok` and `PRAGMA foreign_key_check` is
     empty.
   - If startup fails mid-migration, stop the new process, verify the failure in
     logs, and follow [Section 7 (Restore)](#7-wal-safe-backup-and-clean-handle-restore)
     using your Section 1 snapshot.

---

## 3. Feature-flag rollout and privacy defaults

Enable Agent Observatory in `config.toml`:

```toml
[agent_observatory]
enabled = true
projector_poll_ms = 500
projector_page_rows = 500
projector_page_bytes = 4194304

[agent_observatory.git]
enabled = true
roots = ["/srv/workspace"]
max_depth = 3
max_repositories = 120
reconcile_interval_secs = 60

[agent_observatory.privacy]
include_prompt_content = false
include_tool_content = false
include_command_content = true
include_paths = true
include_user_identity = false
hash_email = true
```

On satellite hosts forwarding AI transcripts over HTTP (`POST /v1/ai-transcripts`),
set:

```bash
CORTEX_AGENT_AI_TRANSCRIPT_FORWARD=true
```

> **Note:** `CORTEX_AGENT_AI_TRANSCRIPT_FORWARD` controls only the heartbeat
> agent's remote HTTP forwarding loop and does not affect local
> `cortex sessions watch` or local SQLite ingestion. If `cortex doctor` reports
> the deprecated legacy key `CORTEX_AGENT_AI_TRANSCRIPTS` (supported through
> Cortex 3.x and scheduled for removal in Cortex 4.0), migrate it explicitly
> with `cortex doctor --fix --yes` (or edit the env file directly when values
> conflict).

Restart `cortex serve mcp` after editing `config.toml`.

---

## 4. Bounded historical backfill and Git reconcile

Both operations are admin-only (`Authorization: Bearer $CORTEX_API_TOKEN` plus
`X-Cortex-Admin-Token: $CORTEX_API_ADMIN_TOKEN`), single-flight (a concurrent
request returns `409 Conflict`), and audit-logged with `caller_ip`.

1. Dry-run a bounded backfill before applying:
   ```bash
   curl -sf -X POST http://127.0.0.1:3100/api/agent-observatory/backfill \
     -H "Authorization: Bearer ${CORTEX_API_TOKEN}" \
     -H "X-Cortex-Admin-Token: ${CORTEX_API_ADMIN_TOKEN}" \
     -H "Content-Type: application/json" \
     -d '{"source":"logs","dry_run":true}' | jq .
   ```
2. Start the live bounded backfill and poll until `status` is `"completed"`:
   ```bash
   JOB_ID=$(curl -sf -X POST http://127.0.0.1:3100/api/agent-observatory/backfill \
     -H "Authorization: Bearer ${CORTEX_API_TOKEN}" \
     -H "X-Cortex-Admin-Token: ${CORTEX_API_ADMIN_TOKEN}" \
     -H "Content-Type: application/json" \
     -d '{"source":"logs"}' | jq -r '.job_id')

   curl -sf "http://127.0.0.1:3100/api/agent-observatory/backfill/${JOB_ID}" \
     -H "Authorization: Bearer ${CORTEX_API_TOKEN}" \
     -H "X-Cortex-Admin-Token: ${CORTEX_API_ADMIN_TOKEN}" | jq .
   ```
   - To cancel cooperatively: `DELETE /api/agent-observatory/backfill/${JOB_ID}`.
   - To restart a failed or cancelled job with lineage: `POST /api/agent-observatory/backfill/${JOB_ID}/restart`.
3. Trigger an explicit Git repository reconcile if needed:
   ```bash
   curl -sf -X POST http://127.0.0.1:3100/api/agent-observatory/reconcile \
     -H "Authorization: Bearer ${CORTEX_API_TOKEN}" \
     -H "X-Cortex-Admin-Token: ${CORTEX_API_ADMIN_TOKEN}" \
     -H "Content-Type: application/json" \
     -d '{"all":true}' | jq .
   ```

---

## 5. OTLP producer configuration and verification

Configure Claude Code, Codex, and Gemini CLI producers using the templates in
`deploy/otel/` (all HTTP/protobuf, bearer-authenticated via `CORTEX_TOKEN`,
never `CORTEX_API_TOKEN`):

- `POST /v1/logs` (4 MiB cap)
- `POST /v1/metrics` (8 MiB cap)
- `POST /v1/traces` (8 MiB cap)

Verify signal intake and run correlation:

```bash
cortex agents status --json
cortex agents list --limit 10 --json
```

---

## 6. UI, API, and diagnostic verification

1. Verify status across CLI, REST, and doctor:
   ```bash
   cortex doctor
   cortex agents status --json
   curl -sf http://127.0.0.1:3100/api/agent-observatory/status \
     -H "Authorization: Bearer ${CORTEX_API_TOKEN}" | jq .
   ```
   Confirm:
   - `enabled == true`
   - `warnings == []` (or only expected informational items)
   - `web.embedded == true` with non-null `source_revision`, `aurora_revision`, and `next_version`
   - `projector.health.status == "ok"`
2. Verify the browser workspace:
   - Open `http://127.0.0.1:3100/app/agents/`
   - Confirm HTTP 200, strict hash-pinned `Content-Security-Policy` (no `unsafe-inline`/`unsafe-eval` in `script-src`), zero console errors, zero external runtime requests.
   - Enter `CORTEX_API_TOKEN`, confirm `[Connected]`, navigate repository -> worktree -> run -> timeline/telemetry, and confirm `Clear token` clears memory state.

---

## 7. Non-destructive disable and safe rollback

Agent Observatory never requires destructive DDL rollback:

1. Set `[agent_observatory].enabled = false` in `config.toml` and restart `cortex serve mcp`.
2. Verify:
   - Projector and Git observer workers do not start.
   - `cortex agents status --json` reports `enabled: false`.
   - Additive Observatory tables remain intact (unused), and canonical syslog, OTLP `/v1/logs`, search, and investigation continue unaffected.

---

## 8. WAL-safe backup and clean-handle restore

1. **Stop** `cortex serve mcp` (and any local `cortex` writers) completely before replacing the database file. Never overwrite a live SQLite file while any handle is open (`cortex db backup` refuses to overwrite the live path).
2. Move the existing database and any stale `-wal`/`-shm` sidecars to an explicit timestamped quarantine directory:
   ```bash
   STAMP=$(date -u +%Y%m%dT%H%M%SZ)
   mkdir -p "/var/backups/cortex/quarantine-${STAMP}"
   mv /data/cortex.db "/var/backups/cortex/quarantine-${STAMP}/"
   mv /data/cortex.db-wal /data/cortex/cortex.db-shm "/var/backups/cortex/quarantine-${STAMP}/" 2>/dev/null || true
   ```
3. Copy the verified WAL-safe backup into `/data/cortex.db` with matching ownership and permissions (`0600` or `0640`), ensuring **no** stale `-wal`/`-shm` files exist beside it.
4. Verify integrity before starting the server:
   ```bash
   sqlite3 /data/cortex.db "PRAGMA integrity_check; PRAGMA foreign_key_check;"
   ```
5. Start `cortex serve mcp` with fresh pool handles.
6. **Post-restore stream expectation:** Any SSE client reconnecting with a `Last-Event-ID` older than the restored outbox window receives `event: observatory.reset` with `data.reason == "cursor_expired"` and automatically takes a fresh snapshot. `sqlite_sequence` is preserved so event IDs never regress.

---

## 9. Projector and Git observer recovery

| Symptom (`cortex doctor` / `status.warnings`) | Cause | Operator action |
| --- | --- | --- |
| `observatory_detail_storage_blocked` / `projector` status `degraded` | Observatory detail tables exceeded 25% of `storage.max_db_size_mb`. Source cursors are held (zero silent loss); canonical `logs` ingest continues. | Increase `CORTEX_MAX_DB_SIZE_MB` or shorten `[agent_observatory.retention]` windows (`spans_days`, `metrics_days`, `events_days`), let hourly retention prune detail, and confirm status returns to `ok`. |
| `projector_lagged` or transient `SQLITE_BUSY` | Sustained write burst or external SQLite lock. | Confirm no external `sqlite3` CLI holds an open transaction; monitor `cortex agents status --json` as the projector drains via exponential retry backoff. |
| `projection_version_mismatch` | Historical runs were projected by an older `projection_version`. | Run a bounded backfill (`POST /api/agent-observatory/backfill` with `source: "logs"`) during low load to refresh runs to the current version. |
| `git_observer_overflow` | Burst filesystem events exceeded the bounded watcher queue; queue coalesced to `FullReconcile`. | Verify `POST /api/agent-observatory/reconcile` (`{"all":true}`) completes cleanly and confirm `[agent_observatory.git].roots` excludes build artifacts/huge trees. |
| `stream_clients_at_capacity` | Active SSE subscribers reached `[agent_observatory.stream].max_clients` (default 256). | Inspect clients holding long-lived streams; excess connections receive `429` safely without impacting ingest. |
| `web_manifest_stale` or `/app` returns `503` | Binary was built without `web/out/cortex-assets.json`. | Rebuild frontend (`pnpm --dir web build`) and recompile `cortex` with `CORTEX_REQUIRE_WEB_BUNDLE=1`. |
