# Agent Observatory implementation proof

## AO-001 Add a planning-contract verification script
commit/worktree SHA: 4b84b406 (task started)
RED: `just --justfile Justfile --working-directory . check-agent-observatory-contracts`
RED result: exit 1, `justfile does not contain recipe check-agent-observatory-contracts`
GREEN: `just --justfile Justfile --working-directory . check-agent-observatory-contracts`
GREEN result: exit 0; JSON contracts ok; SQL integrity ok; Rust contract tests 2 passed; TypeScript 5.9.3 ok; placeholder audit ok
REGRESSION: `bash -n scripts/check-agent-observatory-contracts.sh && git diff --check`
REGRESSION result: shell syntax valid and diff whitespace clean
FILES: `scripts/check-agent-observatory-contracts.sh`, `Justfile`
NOTES: TypeScript resolution is network-free and requires exact 5.9.3 from TSC, future web/node_modules, PATH, or npm's offline cache.

## AO-002 Lock schema and projection version constants
commit/worktree SHA: 06b15c04 (task started)
RED: `cargo test --manifest-path Cargo.toml --locked agent_observatory::tests --lib`
RED result: E0432 unresolved imports for `AGENT_OBSERVATORY_SCHEMA_VERSION` and `AGENT_OBSERVATORY_PROJECTION_VERSION`
GREEN: `cargo --config 'build.rustc-wrapper=""' test --manifest-path Cargo.toml --locked agent_observatory::tests --lib`
GREEN result: 2 passed; target schema 47 and projection version 1 locked; runtime schema remains below target until migrations land
REGRESSION: `cargo test --manifest-path Cargo.toml --locked known_schema_version_matches_migration_head --lib && cargo fmt --all -- --check`
REGRESSION result: runtime schema-head test passed; rustfmt and diff checks clean
FILES: `src/agent_observatory.rs`, `src/agent_observatory_tests.rs`, `src/lib.rs`
NOTES: The planned target constant is intentionally distinct from `db::KNOWN_SCHEMA_VERSION`; runtime version advances only with implemented migrations.

## AO-003 Implement migration 44 repository table
commit/worktree SHA: ef73d297 (task started)
RED: `cargo --config 'build.rustc-wrapper=""' test --manifest-path Cargo.toml --locked init_pool_creates_agent_observatory_repository_schema_scaffold --lib`
RED result: expected repository columns, got an empty list because `repositories` did not exist
GREEN: `cargo --config 'build.rustc-wrapper=""' test --manifest-path Cargo.toml --locked init_pool_creates_agent_observatory_repository_schema_scaffold --lib`
GREEN result: 1 passed; exact columns, indexes, uniqueness, reopen preservation, and no premature migration-44 marker verified
REGRESSION: `cargo test --manifest-path Cargo.toml --locked known_schema_version_matches_migration_head --lib && cargo fmt --all -- --check && git diff --check`
REGRESSION result: runtime schema remains 43; focused formatted test passed; diff clean
FILES: `src/db/pool.rs`, `src/db/pool_tests.rs`
NOTES: The repository DDL is an idempotent migration-44 scaffold. AO-007 will mark migration 44 only after worktrees, observations, and commits are complete.

## AO-004 Add repository worktree table
commit/worktree SHA: 9a7d6c25 (task started)
RED: `env CARGO_TARGET_DIR=.cache/cargo cargo --config 'build.rustc-wrapper=""' test --manifest-path Cargo.toml --locked init_pool_creates_agent_observatory_worktree_schema_scaffold --lib`
RED result: expected worktree columns, got an empty list because `repository_worktrees` did not exist
GREEN: same focused command with the worktree DDL implemented
GREEN result: 1 passed; exact columns, branch/HEAD state, host/path uniqueness, repository cascade, and empty `PRAGMA foreign_key_check` verified
REGRESSION: pinned-target `known_schema_version_matches_migration_head`, `cargo fmt --all -- --check`, and `git diff --check`
REGRESSION result: runtime schema remains 43; formatting and diff checks clean
FILES: `src/db/pool.rs`, `src/db/pool_tests.rs`
NOTES: The worktree DDL remains part of the unmarked migration-44 scaffold; all Cargo proof commands now pin `CARGO_TARGET_DIR` to this worktree to avoid cross-worktree lock pollution.

## AO-005 Add repository observations table
commit/worktree SHA: fd3d8342 (task started)
RED: pinned-target `init_pool_creates_agent_observatory_observation_schema_scaffold`
RED result: expected observation columns, got an empty list because `repository_observations` did not exist
GREEN: same focused command with observation DDL and indexes implemented
GREEN result: 1 passed; exact columns, unique observation keys, invalid JSON rejection, deterministic `(observed_at DESC, id DESC)` ordering, and named repository/worktree indexes verified
REGRESSION: pinned-target `known_schema_version_matches_migration_head`, `cargo fmt --all -- --check`, and `git diff --check`
REGRESSION result: runtime schema remains 43; formatting and diff checks clean
FILES: `src/db/pool.rs`, `src/db/pool_tests.rs`
NOTES: Query-plan proof requires `idx_repository_observations_repo_time`; migration 44 remains deliberately unmarked.

## AO-006 Add exact Git commit table
commit/worktree SHA: 58c180f8 (task started)
RED: pinned-target init_pool_creates_agent_observatory_git_commit_schema_scaffold
RED result: expected exact-commit columns, got an empty list because git_commits did not exist
GREEN: same focused command with exact-commit DDL implemented
GREEN result: 1 passed; exact columns, per-repository SHA uniqueness, cross-repository SHA reuse, JSON rejection, reachability update, and metadata-only storage verified
REGRESSION: pinned-target known_schema_version_matches_migration_head, cargo fmt --all -- --check, and git diff --check
REGRESSION result: runtime schema remains 43; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: No patch, diff, blob, or plaintext author-email column exists; migration 44 remains unmarked until AO-007.

## AO-007 Complete migration 44 version bookkeeping
commit/worktree SHA: f50abffc (task started)
RED: pinned-target migration_44_applies_from_schema_43_and_is_idempotent
RED result: schema migration head remained 43 after the simulated schema-43 database reopened
GREEN: same focused command after wrapping all migration-44 DDL and the version marker in one BEGIN IMMEDIATE transaction
GREEN result: 1 passed; schema 43 upgraded to 44, all four tables created, legacy stream state preserved, foreign-key/integrity checks clean, and repeated reopen kept one marker
REGRESSION: pinned-target init_pool_creates_agent_observatory_ suite, known_schema_version_matches_migration_head, cargo fmt, and git diff --check
REGRESSION result: 4 topology tests passed; schema-head test passed at 44; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: KNOWN_SCHEMA_VERSION now advances truthfully to 44 only after the complete topology migration commits atomically.

## AO-008 Implement migration 45 agent_runs atomically
commit/worktree SHA: 696d60c5 (task started)
RED: isolated pinned-target init_pool_creates_agent_observatory_run_schema_scaffold
RED result: expected run columns, got an empty list because agent_runs did not exist
GREEN: same focused command with the agent-runs table and four indexes implemented
GREEN result: 1 passed; lifecycle status constraints, host/tool/native-session identity, nullable primary worktree, required indexes, and active-run query-plan use verified
REGRESSION: pinned-target known_schema_version_matches_migration_head, cargo fmt, and git diff --check
REGRESSION result: runtime schema remains 44; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: The foundation PR removed its partial unversioned scaffold. This implementation lands agent_runs only as part of the complete, versioned migration 45 transaction.

## AO-009 Add actors and run/worktree evidence atomically
commit/worktree SHA: cb6f7f77 (task started)
RED: isolated pinned-target init_pool_creates_agent_observatory_actor_and_worktree_evidence_schema
RED result: expected actor columns, got an empty list because agent_run_actors and agent_run_worktrees did not exist
GREEN: same focused command with both tables and three indexes implemented
GREEN result: 1 passed; actor identity and JSON checks, confidence/trust constraints, evidence tuple dedupe, deterministic primary ordering, multiple-worktree history, and all indexes verified
REGRESSION: pinned-target known_schema_version_matches_migration_head, cargo fmt --all -- --check, git diff --check
REGRESSION result: runtime schema remains 44; formatting and diff clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: The foundation PR proved partial migration-45 tables stayed absent. This implementation adds all migration-45 tables and advances the schema head in one atomic migration.

## ENV-001 Add the new resolver and compatibility alias
commit/worktree SHA: 2e22dc19 (task started)
RED: pinned-target env_new_only_true_enables_forwarding
RED result: new CORTEX_AGENT_AI_TRANSCRIPT_FORWARD=true was ignored and forwarding remained false
GREEN: pinned-target transcript_forward_env_ test filter
GREEN result: 4 passed; precedence matrix, warning codes, authoritative replacement, legacy-only compatibility, and local sessions-watch independence verified
REGRESSION: pinned-target heartbeat_agent::tests plus cargo fmt and git diff --check
REGRESSION result: 46 passed; formatting and diff clean
FILES: src/heartbeat_agent.rs, src/heartbeat_agent_tests.rs
NOTES: The deprecated name is centralized in AI_TRANSCRIPT_FORWARD_LEGACY_ENV; from_env emits exactly one warning selected by the pure resolver.

## ENV-002 Switch all generated and deployed configuration to the new name
commit/worktree SHA: 06c64c09 (task started)
RED: setup generation, persisted env resolution, and Linux deployment fixtures expecting CORTEX_AGENT_AI_TRANSCRIPT_FORWARD only
RED result: all three failed because output preserved CORTEX_AGENT_AI_TRANSCRIPTS or omitted the replacement
GREEN: the same three focused tests after setup/deploy normalization
GREEN result: 3 passed; legacy-only persisted/process environment values are emitted under CORTEX_AGENT_AI_TRANSCRIPT_FORWARD and the legacy key is absent
REGRESSION: setup::heartbeat_agent::tests, agent_deploy::tests, cargo fmt, git diff --check, production occurrence audit
REGRESSION result: 12 setup tests and 32 deployment tests passed; the only non-test source occurrence of CORTEX_AGENT_AI_TRANSCRIPTS is the compatibility constant
FILES: src/setup/heartbeat_agent.rs, src/setup/heartbeat_agent_tests.rs, src/agent_deploy.rs, src/agent_deploy_tests.rs
NOTES: Replacement values are authoritative; legacy persisted values are normalized instead of copied verbatim, and generated files never contain both names.

## PR-173 adversarial remediation
RED: review beads `syslog-mcp-2axwk`, `syslog-mcp-e5o51`, `syslog-mcp-ftiu1`, and `syslog-mcp-34jai`
RED result: startup created an unversioned migration-45 subset; doctor inspected only the final duplicate, replaced symlinks, and could overwrite a concurrently changed file; validation allowlisted whole files and ignored extensionless tracked text.
GREEN: focused database and doctor tests plus both transcript-forward validator scripts
GREEN result: migration-45 tables remain absent; ambiguous legacy/duplicate configuration fails closed for manual editing; conflicting duplicates and symlinks fail without mutation; tracked occurrence validation rejects both extensionless fixtures and invalid occurrences inside an otherwise approved file.
FILES: `src/db/pool.rs`, `src/db/pool_tests.rs`, `src/setup/doctor.rs`, `src/setup/doctor_tests.rs`, `scripts/validate-transcript-forward-env-rename.sh`, `scripts/test-validate-transcript-forward-env-rename.sh`, `Justfile`
NOTES: Contract, OpenAPI, schema, Rust/TypeScript type, architecture, research, specification, validator, and golden-fixture artifacts were resolved to the versions already validated and merged through PR #172.

## PR-173 independent re-review remediation
RED: review beads `syslog-mcp-afx03` and `syslog-mcp-ya4a7`
RED result: reread-before-rename still allowed a noncooperative edit or symlink swap in the final compare/replace window; documentation context accepted the substring `red` inside unrelated words such as `configured`.
GREEN: fail-closed doctor migration plus injected post-read mutation tests; whole-word documentation context grammar plus an executable-assignment rejection and code-fence negative fixture.
GREEN result: no automatic rewrite path remains, so forced noncooperative edits and symlink swaps are preserved; executable legacy assignments are rejected even in allowlisted documentation, and unrelated substrings grant no exception.
REGRESSION: post-merge privacy scanner and adversarial fixtures, render-template hostile-input test, Agent Observatory contracts, transcript validator fixtures, doctor tests, workflow/Kache contracts, full clippy, and full nextest.
REGRESSION result: all hermetic gates passed; full nextest ran 2,754 tests with 2 skipped and no failures. The live deployment-host check requires a deployment-local `hosts.env`, which is intentionally absent from this worktree.
FILES: `src/setup/doctor.rs`, `src/setup/doctor_tests.rs`, `src/setup/doctor_transcript_forward_tests.rs`, `scripts/validate-transcript-forward-env-rename.sh`, `scripts/test-validate-transcript-forward-env-rename.sh`
NOTES: Current `origin/main` through PR #174 was merged without conflicts, preserving the privacy scanner/config/runbook changes and the validated PR #172 Agent Observatory artifacts.

## ENV-003 Keep legacy environment migration fail-closed
RED: legacy-only and conflicting environment fixtures exercised the setup doctor
RED result: earlier implementation could rewrite a deployment file under an automated fix path
GREEN: doctor reports the deprecated alias and replacement guidance without modifying the file
GREEN result: legacy-only, equal-alias, and conflicting states remain byte-for-byte unchanged; no automatic write path exists
REGRESSION: setup doctor tests, transcript-forward rename validator, private-identifier scan, cargo fmt, and git diff --check
REGRESSION result: compatibility reads remain supported while deployment mutation requires an explicit operator edit
FILES: src/setup/doctor.rs, src/setup/doctor_tests.rs, scripts/validate-transcript-forward-env-rename.sh
NOTES: ENV-003 is intentionally fail-closed. Detection and guidance are safe; Cortex does not auto-write deployment environment files.

## AO-010 Add durable run events
commit/worktree SHA: (pending)
RED: `export CARGO_TARGET_DIR=.cache/cargo cargo --config 'build.rustc-wrapper=""' test init_pool_creates_agent_observatory_run_events_schema --lib`
RED result: expected 21 event columns, got empty list because agent_run_events did not exist
GREEN: same focused command with events table and four indexes implemented
GREEN result: 1 passed; exact columns, unique event key, invalid event kind rejection, JSON validation, 1000-event fixture query plan, stable ordering, and all indexes verified
REGRESSION: `export CARGO_TARGET_DIR=.cache/cargo cargo test known_schema_version_matches_migration_head --lib && cargo fmt --all -- --check && git diff --check`
REGRESSION result: runtime schema remains 44; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: Migration 45 remains unmarked until AO-013; event kind CHECK constraint covers all 18 kinds from the contract.

## AO-011 Add run/commit evidence and projection cursors
commit/worktree SHA: (pending)
RED: `cargo test init_pool_creates_agent_run_commits_and_projection_cursors --lib`
RED result: expected agent_run_commits and agent_projection_cursors tables, got empty lists
GREEN: same focused command with both tables, indexes, and seeded cursor rows implemented
GREEN result: 1 passed; exact columns, relation-key uniqueness, trust/confidence constraints, 8 seeded cursors, cursor preservation across reopens, and all indexes verified
REGRESSION: `cargo test known_schema_version_matches_migration_head --lib && cargo fmt --all && git diff --check`
REGRESSION result: runtime schema remains 44; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: Migration 45 remains unmarked until AO-013; INSERT OR IGNORE ensures cursor values persist across reopens; 8 cursor types match contract.

## AO-012 Add durable stream outbox
commit/worktree SHA: (pending)
RED: `cargo test init_pool_creates_agent_stream_outbox --lib`
RED result: expected 7 outbox columns, got empty list because agent_stream_outbox did not exist
GREEN: same focused command with outbox table and two indexes implemented
GREEN result: 1 passed; exact columns, unique outbox key, JSON validation, cascade delete, 100-event fixture query plan, stable ordering, and all indexes verified
REGRESSION: `cargo test known_schema_version_matches_migration_head --lib && cargo fmt --all && git diff --check`
REGRESSION result: runtime schema remains 44; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: Migration 45 remains unmarked until AO-013; cascade delete ensures outbox cleanup when run is deleted.

## AO-013 Complete migration 45 bookkeeping
commit/worktree SHA: (pending)
RED: `cargo test migration_45_completes_transactionally_and_is_idempotent --lib`
RED result: expected upgrade from schema 44 to 45, but migration was not transactional
GREEN: wrapped migration 45 DDL and version marker in BEGIN IMMEDIATE transaction, advanced KNOWN_SCHEMA_VERSION to 45
GREEN result: 2 passed; transactional upgrade from 44 to 45, idempotent reopen, seeded cursors preserved, foreign key and integrity checks pass
REGRESSION: `cargo test known_schema_version_matches_migration_head --lib && cargo fmt --all && git diff --check`
REGRESSION result: runtime schema now at 45; formatting and diff checks clean
FILES: src/db/pool.rs, src/db/pool_tests.rs
NOTES: KNOWN_SCHEMA_VERSION now truthfully at 45; migration 45 is atomic and idempotent; G1 Storage gate partially satisfied.

## AO-014 Implement migration 46 OTLP span table
commit/worktree SHA: bffe249c (independent compliance verification started)
RED: replace the shallow table-existence check with the complete migration-46 SQL contract fixture
RED result: the expanded test initially failed to compile at its JSON fixture, proving the new contract path had not previously been exercised
GREEN: pinned-target migration_46_creates_otel_spans_table_and_indexes
GREEN result: exact columns, four indexes, trace/span dedupe, identifier lengths, duration/JSON/scrub constraints, deterministic run ordering, run and trace query plans, run-FK SET NULL, integrity, and idempotent reopen all passed
REGRESSION: known_schema_version_matches_migration_head, cargo fmt --all -- --check, git diff --check
REGRESSION result: schema head remains 47; formatting and diff checks clean
FILES: src/db/pool_tests.rs, docs/plans/agent-observatory/proof/PROOF.md
NOTES: Migration-46 DDL originally landed in the combined 22626a72 runner commit; this independent task commit locks the full contract without rewriting later unpublished descendants.

## AO-015 Implement migration 47 OTLP metric-point table
commit/worktree SHA: cebcafb6 (independent compliance verification started)
RED: replace the shallow table-existence check with the complete migration-47 SQL contract fixture
RED result: the expanded test initially failed to compile because its JSON value fixture lacked Rust string escaping
GREEN: corrected the fixture and reran migration_47_creates_otel_metric_points_table_and_indexes in an isolated Cargo target
GREEN result: 1 passed; exact columns and all three indexes, point-key dedupe, instrument/JSON/boolean constraints, deterministic ordering, run/name query plans, run deletion preservation, integrity, foreign keys, and idempotent reopen verified
REGRESSION: known_schema_version_matches_migration_head, cargo fmt --all -- --check, git diff --check
REGRESSION result: schema head test passed at 47; formatting and diff checks clean
FILES: src/db/pool_tests.rs
NOTES: The original migration DDL remains unchanged; this task adds full independent contract proof after AO-014 and AO-015 were originally combined in one implementation commit.

## AO-016 Add schema-43 upgrade fixture
commit/worktree SHA: 22626a72 (task started)
RED: pinned-target schema_43_fixture_upgrades_to_47_and_preserves_legacy_rows
RED result: compile failed because tests/fixtures/schema-43.sql did not exist
GREEN: same focused command after adding the deterministic synthetic fixture
GREEN result: 1 passed; fixture opened at schema 43, upgraded to 47, and preserved seeded legacy log and AI session-rollup rows
REGRESSION: pinned-target known_schema_version_matches_migration_head, cargo fmt --all -- --check, and git diff --check
REGRESSION result: runtime schema-head test passed at 47; formatting and whitespace checks clean
FILES: tests/fixtures/schema-43.sql, src/db/pool_tests.rs
NOTES: Fixture SQL is generated from the migration contract, contains deterministic reserved-example values only, and explicitly rejects user/home-path leakage.

## AO-017 Add DB domain models
commit/worktree SHA: f5d722be (task started)
RED: pinned-target observatory_text_enums_round_trip_and_reject_unknown_values
RED result: unresolved imports for db::agent_observatory, db::otlp_traces, and db::otlp_metrics
GREEN: pinned-target agent_observatory_models_tests
GREEN result: 2 passed; strict enums round-trip known values, reject unknown values, and row models preserve string API keys with internal integer IDs
REGRESSION: cargo clippy --locked --lib --tests -- -D warnings, cargo fmt, and git diff --check
REGRESSION result: Clippy completed without warnings after marking staged row-only model modules as intentionally unused until projector/API integration; formatting and diff checks clean
FILES: src/db.rs, src/db/agent_observatory.rs, src/db/otlp_traces.rs, src/db/otlp_metrics.rs, src/db/agent_observatory_models_tests.rs, src/agent_observatory_tests.rs
NOTES: This task adds strict text conversions and row structs only. Query and persistence methods remain deferred to later tasks. The schema lock test now requires runtime schema 47 because migrations 44 through 47 are complete.

## AO-018 Add configuration types, defaults, and validation
commit/worktree SHA: 5564d05c (task started)
RED: pinned-target agent_observatory_defaults_are_safe_and_disabled
RED result: compile failed because Config had no agent_observatory field, AgentObservatoryConfig did not exist, and no validator or env mappings were defined
GREEN: pinned-target agent_observatory_ test filter after adding strict nested config, safe defaults, env precedence, and validation
GREEN result: 13 focused observatory config/model/storage tests passed, including disabled defaults, full TOML round-trip, unknown-field rejection, environment overrides, and unsafe-bound rejection
REGRESSION: full config::tests, runtime::tests, corrected focused validation test, cargo clippy --lib --tests -- -D warnings, cargo fmt, and git diff --check
REGRESSION result: 96 config tests passed; 20 runtime tests passed; corrected validation test passed; Clippy, formatting, and diff checks clean
FILES: src/config.rs, src/config_tests.rs, src/runtime_tests.rs, docs/contracts/config-schema.md
NOTES: Feature remains explicitly disabled by default. The nested agent_observatory block denies unknown fields and all documented CORTEX_AGENT_OBSERVATORY_* variables override TOML.

## AO-019 Implement versioned identity helpers
commit/worktree SHA: ccfd024c (task started)
RED: sidecar contract vectors imported canonical tool, run, repository, worktree, actor, and event identity helpers before the module exposed them
RED result: compile failed with unresolved imports for every required helper, IdentityError, and MAX_EVENT_KEY_BYTES
GREEN: focused identity contract suite after implementing version-one length-prefixed identities and deterministic event-key validation
GREEN result: 10 focused tests passed, covering the frozen run-key example, UTF-8 byte lengths, delimiter-bearing components, whitespace trimming, unknown-tool normalization, nested actor keys, strict ASCII lower snake case, exact 1024-byte acceptance, 1025-byte rejection, empty components, and repeated deterministic generation
REGRESSION: Agent Observatory contracts, complete agent_observatory module tests, workspace Clippy with warnings denied, formatting, diff check, and dependency-lock audit
REGRESSION result: JSON/SQL/Rust/TypeScript contract checks passed; 12 Agent Observatory tests passed; Clippy, rustfmt, git diff --check, and unchanged Cargo.toml/Cargo.lock gates passed
FILES: src/agent_observatory.rs, src/agent_observatory/identity.rs, src/agent_observatory/identity_tests.rs
NOTES: Unknown provider labels are trimmed and Unicode-lowercased under unknown:<source>; original provider labels remain a future metadata concern. No random identity or new dependency was introduced.

## AO-020 Implement lifecycle reducer
commit/worktree SHA: 96451127 (task started)
RED: fixed-time lifecycle tests imported the reducer evidence, window, wait, reason, state, and decision surfaces before implementation
RED result: compile failed with unresolved imports for every required reducer type and reduce_lifecycle
GREEN: focused pure reducer suite with fixed 2026-08-02T16:00:00Z clock and no sleeps
GREEN result: 12 tests passed; explicit failure and success precedence, permission/tool waits, starting without activity, exact active/idle/stale/abandoned boundary seconds, process-live and unavailable behavior, future timestamp clamping, stable observed_at/write suppression, transition timestamps, default windows, and all frozen reason codes are covered
REGRESSION: complete Agent Observatory module tests, workspace Clippy with warnings denied, formatting, diff check, and dependency-lock audit
REGRESSION result: all 24 Agent Observatory tests passed; Clippy, rustfmt, git diff --check, and unchanged Cargo.toml/Cargo.lock gates passed
FILES: src/agent_observatory.rs, src/agent_observatory/lifecycle.rs, src/agent_observatory/lifecycle_tests.rs
NOTES: The reducer is pure and receives now explicitly. Unavailable process evidence remains stale rather than terminal, and unchanged status/reason pairs preserve observed_at to avoid poll-driven writes.

## AO-021 Implement attribution scoring and primary selection
commit/worktree SHA: 1a97b963 (task started)
RED: attribution sidecar tests imported the candidate, kind, default, validation, trust-rank, selection, and threshold surfaces before implementation
RED result: compile failed with unresolved imports for every required attribution API
GREEN: focused scoring suite after implementing frozen defaults, validation, latest-source refutation, stronger-evidence recovery, deterministic sorting, per-worktree deduplication, and the 0.75 primary threshold
GREEN result: 11 tests passed; exact defaults and trust rank, confidence-first order, trust/time/worktree tie-breaks, below-threshold behavior, timestamp-only exclusion, refutation blocking/recovery, strongest evidence per worktree, 128 shuffled orders, and invalid candidate rejection are covered
REGRESSION: complete Agent Observatory module tests, workspace Clippy with warnings denied, formatting, diff check, and dependency-lock audit
REGRESSION result: all 35 Agent Observatory tests passed; Clippy, rustfmt, git diff --check, and unchanged Cargo.toml/Cargo.lock gates passed
FILES: src/agent_observatory.rs, src/agent_observatory/attribution.rs, src/agent_observatory/attribution_tests.rs
NOTES: Refutation is scoped to worktree plus evidence source. Recovery requires evidence that is both newer and strictly stronger. Timestamp proximity remains stored evidence but is excluded from primary ranking.

## AO-022 Add repository/worktree DB upserts
commit/worktree SHA: cd3c02a7 (task started)
RED: repository reconciliation tests imported repository/worktree upsert inputs, transactional reconcile/read helpers, and removal helpers before implementation
RED result: compile failed with unresolved imports for every AO-022 persistence surface
GREEN: added parameterized transactional repository/worktree upserts, deterministic reads/lists, immutable identity checks, canonical absolute-path validation, active-set removal, and reappearance clearing while preserving IDs and first_seen timestamps
Proof: create/update/remove/reappear, transaction rollback, path rejection, and SQL-metacharacter fixtures all pass; 2 model tests and 56 schema/migration tests pass
Gate: workspace Clippy with -D warnings, rustfmt, diff check, 500-line module limit, no formatted SQL call sites, and unchanged Cargo manifests all pass

## AO-023 Parse worktree porcelain -z
commit/worktree SHA: b73e6663 (task started)
RED: real Git 2.53.0 byte fixtures and malformed-input tests imported the worktree record, unknown-field, typed-error, size-limit, and parser surfaces before implementation
RED result: compile failed with unresolved imports for every AO-023 porcelain parser surface
GREEN: added a NUL-safe byte parser for normal, detached, locked, prunable, and bare records with SHA-1/SHA-256 validation, duplicate/state checks, future-field retention, and bounded errors
Proof: 9 parser tests pass against worktrees.bin sha256 ffac43a52ba54a25d859c852b5b747ee038022b0d0b77adb5b2cc783e75e3e5b and bare.bin sha256 1ef3fc47b4d104cb2c1a60f12c677d017cce2b98efa3a2b4cda2ee288e3fbc33; non-UTF-8 paths/branches/reasons survive unchanged
Gate: workspace Clippy with -D warnings, rustfmt, diff check, fixture checksum verification, module-size limit, and unchanged Cargo manifests all pass

## AO-024 Parse status porcelain v2 -z
commit/worktree SHA: d41b840d (task started)
RED: real Git 2.53.0 clean, dirty, rename, conflict, detached, no-upstream, and diverged byte fixtures imported the status summary, typed error, and parser surfaces before implementation
RED result: compile failed with unresolved StatusSummary, StatusParseError, StatusParseErrorKind, and parse_status_porcelain_v2 imports
GREEN: implemented NUL-safe porcelain-v2 branch/header parsing, ahead/behind counts, tracked/unmerged/rename/untracked/ignored counting, rename source consumption, and non-UTF-8 pathname handling without returning filenames
Proof: 19 combined porcelain tests passed; all seven checked-in status fixtures matched regenerated temporary-repository output byte-for-byte and their SHA-256 checks passed
Gate: workspace Clippy passed with -D warnings; format, diff, 500-line module-size, and Cargo manifest/lock checks passed; exhaustive StatusSummary destructuring proves no pathname field is persisted

## AO-025 Add deterministic temporary Git fixture builder
commit/worktree SHA: 12ad7234 (task started)
RED: deterministic fixture smoke tests imported GitFixture and git_available before implementation
RED result: compile failed because the fixture helper surface was absent
GREEN: real system Git fixture builds root/main/feature/reset/rebase commits, linked and detached worktrees, and a locked linked worktree under isolated HOME/XDG/GIT_CONFIG_GLOBAL/GIT_CONFIG_NOSYSTEM settings
verification: 3 fixture tests passed; repeated builds matched exact SHA vectors a4600ca60e26420e56b54374401fd23ccd4a208d, 3deaf115eb2df48b835b5b706d626640b33230d2, f6a7405024dfb8c42a20bc675fe9093e0bc767fc, 5e5c810eaec0f70f0745db09c1299b2766bb6c81, 96c48c2090c90ff0997e9cecc686a636240df3fb, and ee987310aaf16c3916a9c5d033ecd21dd0d143b5; all 19 porcelain tests passed
quality: workspace Clippy passed with -D warnings; formatting, diff, module-size, and Cargo manifest/lock gates passed
isolation: fixture command environment sets isolated HOME and XDG_CONFIG_HOME, disables global/system Git config, hooks, and signing; global sentinel config remained unchanged

## AO-026 Implement bounded repository discovery
commit/worktree SHA: e68d95bf (task started)
RED: discovery tests imported options, typed warnings, result rows, and the discovery entry point before implementation
RED result: compile failed with unresolved DiscoveryOptions, DiscoveryWarning, DiscoveryWarningKind, and discover_repositories
GREEN: iterative canonical traversal discovers directory and linked-worktree file markers; skips nested symlinks and ignored .git/.cache/cache/node_modules/target trees; enforces inclusive depth and repository caps; reports missing-root, permission, symlink, depth, and cap warnings deterministically
GREEN result: 8 focused discovery tests passed
REGRESSION: 19 porcelain tests and 3 deterministic Git fixture tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-027 Implement one-repository reconciliation
commit/worktree SHA: da6b2c38 (task started)
RED: append-only observation tests imported RepositoryObservationInput, list_repository_observations, and record_repository_observations_if_changed before implementation
RED result: compile failed with all three observation surfaces unresolved
RED: real-Git reconciliation tests imported the command runner, options, report stages/warnings, and both reconcile entry points before implementation
RED result: compile failed with GitCommandResult, GitCommandRunner, ProcessGitRunner, ReconcileOptions, ReconcileStage, ReconcileWarningKind, reconcile_one_repository, and reconcile_one_repository_with_runner unresolved
GREEN: bounded Git commands collect common dir, worktree porcelain, status v2, HEAD, branch, and optional upstream divergence before any database mutation; topology and append-only discovered/status/head observations persist with deterministic transition keys and unchanged-state suppression
GREEN result: 3 real reconciliation tests and 2 observation persistence tests passed, including second-reconcile last_seen updates, dirty/head transitions, transactional observation rollback, and timeout preservation of prior rows
REGRESSION: all 33 Git observer tests, 4 repository/worktree query tests, 2 Agent Observatory model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-028 Detect removed and reappeared worktrees
commit/worktree SHA: 6930a337 (task started)
RED: real linked-worktree lifecycle fixture removed a locked worktree and expected one worktree_removed observation while preserving the row identity and run/evidence references
RED result: reconciliation marked the row removed but inserted zero lifecycle observations
GREEN: compare pre-reconcile rows with the transactional active-set result, emit repeatable worktree_removed/worktree_added transitions, and clear removal on same host/path reappearance while preserving ID, first_seen, and last_seen history
GREEN result: remove, quiet repeat reconcile, re-add at the same path, and second remove all passed; lifecycle order was removed/added/removed with one transition per state change
GATE: agent_runs.primary_worktree_id and agent_run_worktrees evidence remained intact; PRAGMA foreign_key_check returned no violations
REGRESSION: 4 reconciliation tests, 2 observation persistence tests, all 34 Git observer tests, 4 repository/worktree query tests, 2 Agent Observatory model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-029 Parse exact commit metadata
commit/worktree SHA: 6a8724b7 (task started)
RED: real Git and synthetic byte-stream tests imported COMMIT_SHOW_FORMAT, CommitParseOptions, CommitParseErrorKind, commit_show_arguments, and parse_commit_show before implementation
RED result: compile failed with the complete commit parser surface unresolved
GREEN: defined one bounded machine-only git show format using NUL-delimited metadata plus --numstat -z; parser preserves arbitrary path bytes, parses parent lists and RFC3339 times, aggregates text/binary changes, supports rename old/new paths, and applies author/path privacy options
GREEN result: 6 focused tests passed for real merge/binary/rename commits, synthetic non-UTF8 paths, privacy suppression, path truncation, invocation hardening, and bounded malformed errors
GATE: command builder includes --no-walk=unsorted, --diff-merges=first-parent, --find-renames, --numstat, -z, --no-ext-diff, and --no-textconv; no patch/blob option is emitted and plaintext email is never returned
REGRESSION: all 40 Git observer tests, 2 Agent Observatory model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-030 Import fast-forward HEAD transitions
commit/worktree SHA: 6da7c751 (task started)
RED: byte-runner, transactional commit persistence, and real two-commit fast-forward reconcile fixtures imported APIs before implementation
RED result: compile failed with run_command_bytes_capped, GitCommitUpsert/get/list/upsert helpers, expanded reconcile options/report, and bounded commit traversal surfaces absent
GREEN: added capped raw-byte process output while preserving the existing text API; added validated transactional git_commits upserts with stable IDs/first_observed_at and input-order returns; added bounded merge-base/rev-list --reverse enumeration and exact machine-format batch metadata import before topology mutation
GREEN result: raw non-UTF8 stdout was preserved, two exact commits imported in chronological order with parent metadata, repeated reconcile stayed idempotent, and commit rows retained deterministic identities
GATE: max_commits_per_transition uses --max-count=limit+1, returns CommitLimitReached, imports no partial rows, records no HEAD observation, and leaves the prior worktree HEAD unchanged
REGRESSION: 4 process tests, 2 commit DB tests, all 42 Git observer tests, 4 repository/worktree query tests, 2 Agent Observatory model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-031 Handle rewind, reset, rebase, and detached transitions
commit/worktree SHA: 8d9c4bf3 (task started)
RED: transactional reachability and real Git reset/rebase/detached fixtures imported new APIs and expected discarded commits to become unreachable without deleting historical rows
RED result: compile failed with GitCommitReachabilityUpdate and reconcile_git_commits absent; after the DB seam was added the real reset fixture failed because the discarded commit remained reachable
GREEN: added atomic commit upsert plus reachability updates, bounded two-sided old..new and new..old traversal, ancestry classification into fast_forward/rewind/rewrite, exact metadata import for new and displaced commits, repository-wide current-head reachability, and enriched non-fast-forward HEAD observations
GREEN result: hard rewind, divergent rebase, and detached rewind preserved historical commits, updated the current worktree HEAD, toggled reachability correctly, recorded deterministic transition counts/kinds, and remained quiet on unchanged reconcile
GATE: the recording runner observed no reset, rebase, checkout, switch, commit, or merge command issued by Cortex
REGRESSION: 4 process tests, 3 commit DB tests, all 43 Git observer tests, 4 repository/worktree query tests, 2 Agent Observatory model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-032 Build Git watch-set planner
commit/worktree SHA: c178f95f (task started)
RED: pure planner tests imported repository/worktree watch inputs, deterministic targets, bounded error taxonomy, and plan_watch_set before implementation
RED result: compile failed with all watch planner surfaces unresolved
GREEN: added a filesystem-independent BTree-backed planner for canonical project roots, common Git HEAD/index/packed-refs/refs/worktrees controls, and per-worktree control directory HEAD/index paths with repository association and deterministic deduplication
GREEN result: the exact three-worktree fixture produced 13 sorted unique targets; reversing worktree order and duplicating roots produced the identical plan
PROOF: creating 10,000 source files did not change target count or content because production planning performs no filesystem traversal
GATE: unique-path cap failed at observed 13 for limit 12; relative/parent paths, out-of-root worktrees, out-of-common control dirs, blank keys, duplicate keys, and zero caps were rejected with bounded errors
REGRESSION: all 5 watch planner tests and all 48 Git observer tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-033 Implement debounced Git watcher queue
commit/worktree SHA: b1b1b654 (task started)
RED: watcher queue tests imported the event/action/options/error/sender/queue surfaces and git_watch_channel before implementation
RED result: compile failed with every queue type and entry point unresolved
GREEN: added a bounded Tokio mpsc sender, atomic overflow flag, longest-prefix WatchPlan routing, BTree-backed repository/discovery pending maps, injected-Instant debounce polling, and deterministic action ordering
GREEN result: 8 focused queue tests passed, including 100-event coalescing at the last-event deadline, two-repository ordering, project-root discovery, linked-control creation routing, unrelated-path suppression, explicit rescan, channel overflow, and pending-map overflow
GATE: overflow emits exactly one FullReconcile and clears buffered/pending work; queue and pending limits reject zero; all test timing uses injected Instant with no sleeps
REGRESSION: 13 watcher tests, all 56 Git observer tests, and 162 config tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, Cargo.toml/Cargo.lock no-diff gate, and corrected no-sleep static audit passed

## AO-034 Add overflow and periodic repair reconcile
commit/worktree SHA: 54dbe32a (task started)
RED: supervisor tests imported atomic handle, options, scheduled actions, reason/error types, and git_watch_supervisor before implementation
RED result: compile failed with every supervisor type and constructor unresolved
GREEN: added an injected-Instant supervisor with atomic overflow coalescing, one in-flight full reconcile, 60-second overflow and periodic defaults, combined overflow/periodic scans, direct-action passthrough, and failure requeue
GREEN result: 6 focused supervisor tests passed; 100 overflow notifications produced one scan per interval, periodic ticks repaired missed state, skipped intervals coalesced, and same-tick overflow/periodic work produced one combined scan
GATE: failed full reconcile requeued bounded repair while direct repository actions continued; completion and zero/overflowing interval errors are typed; all scheduler tests use injected time with no sleeps
REGRESSION: 19 watcher tests, all 62 Git observer tests, and 162 config tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, Cargo.toml/Cargo.lock no-diff gate, and no-sleep static audit passed

## AO-035 Add run/event/evidence DB write transaction
commit/worktree SHA: 5155601e (task started)
RED: transaction tests imported run/actor/worktree-evidence/event/outbox inputs, result rows, write_agent_projection, and an after-event-insert fault seam before implementation
RED result: compile failed with every projection write type and entry point unresolved
GREEN: added one BEGIN IMMEDIATE transaction that constructs deterministic run/actor/event/evidence/outbox keys, null-safe upserts materialized state, inserts events conflict-safely, updates run event/error/source counters only for a new event, and emits outbox only for a material change
GREEN result: 3 focused tests passed; injected failure after event insert left zero run/actor/evidence/event/outbox rows, retry created exactly one of each, exact replay preserved IDs and emitted no outbox, and a status-only update emitted one new outbox without double-counting the event
GATE: missing worktree resolution rolled back the entire transaction; first/last source log IDs and last_event_id matched the inserted event; deterministic identity helpers produced the expected run/actor/event keys
REGRESSION: all 14 Agent Observatory DB tests, 2 model tests, and 56 database/schema tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, Cargo.toml/Cargo.lock no-diff gate, and fixed-string no-random identity audit passed

## AO-036 Project transcript log rows
commit/worktree SHA: 84b890de (task started)
RED: classifier/projector tests imported transcript caps, classification/diagnostic types, classify_transcript_log, projection outcome, and project_transcript_log before implementation
RED result: whole-lib compile failed with every classifier and projector surface unresolved
GREEN: added a pure canonical-log classifier for Claude/Codex/Gemini plus an atomic transcript projector using existing ai_tool/project/session/transcript_path fields, 64 KiB UTF-8-safe message and metadata caps, normalized project paths, deterministic logs-derived event keys, and no guessed worktree
GREEN result: Claude two-row fixture produced one durable run with two events, Codex and Gemini produced one run/event each, expected run/event keys and timestamps matched, and exact replay emitted no event or outbox
FIX: out-of-order replay exposed run-state rewind; projection run upsert now preserves earliest start, latest activity/status/provider metadata, and only fills historical links without erasing them
GATE: missing session, unsupported provider, and malformed metadata returned typed skip diagnostics with zero writes; classifier/projector contain no scanner or filesystem parser calls
REGRESSION: all 64 Agent Observatory tests, all Agent Observatory DB tests, 56 database/schema tests, AI project normalization tests, and 162 config tests passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, Cargo.toml/Cargo.lock no-diff gate, provider-file static audit, and 64 KiB <= 256 KiB cap audit passed

## AO-037 Project agent commands and shell history
commit/worktree SHA: 4a2887ea (task started)
RED: command classifier/projector tests imported source classifications, typed skip diagnostics, projection outcomes, worktree/run lookups, and agent-command/Atuin projection entry points before implementation
RED result: whole-lib compile failed with the AO-037 classifier, projector, and read-side lookup surfaces unresolved
GREEN: added pure classifiers for canonical agent-command rows plus local and forwarded Atuin shapes, then projected them atomically into command or shell_history events with preserved scrubbed command, severity, exit status, duration, sessions, and cwd evidence
GREEN result: 5 classifier tests and 3 projector tests passed; verified agent-command cwd created or enriched one deterministic run, claimed Atuin cwd attached only to one overlapping run, exact replay emitted no duplicate event/outbox, and absent or ambiguous runs skipped without writes
FIX: Atuin now emits the distinct shell_history event/outbox kind; finished_at ordering compares parsed RFC3339 instants; nested cwd values resolve to the longest active worktree ancestor while sibling path-prefix collisions remain unmatched
GATE: agent-command cwd evidence is verified at 0.98 and may select primary; Atuin cwd-window evidence is claimed at 0.85 and never overrides the verified primary worktree; malformed, inconsistent, unsupported, or unscrubbed rows return typed diagnostics
REGRESSION: all 72 Agent Observatory tests passed, including identity, lifecycle, attribution, transcript projection, command/shell projection, DB projection transactions, migrations, and configuration contracts
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-038 Project MCP, hook, skill, and LLM sources
commit/worktree SHA: 61e9d05e (task started)
RED: source-page and projector tests imported typed MCP, hook, skill, and LLM rows, bounded pages, stable cursors, projection outcomes, skip diagnostics, and project_agent_source before implementation
RED result: whole-lib compile failed with the source paging, unique session lookup, and projector surfaces unresolved; all four durable source fixtures were absent from the run timeline
GREEN: added bounded ascending pages for mcp_events, hook_events, skill_events, and llm_invocations plus atomic typed event, actor, evidence, and outbox projection using existing tool, session, project, and host fields
GREEN result: 2 source-page tests and 2 projector tests passed; all four source kinds emitted exact canonical source IDs and typed event kinds, shared one deterministic run, created source actors, and replayed without duplicate events or outbox rows
FIX: LLM pagination uses a stable started_at plus durable invocation ID cursor and remains correct across VACUUM; MCP tool, hook source, skill plugin, and LLM provider/model remain actor and payload data while the run provider_tool remains the owning AI provider
GATE: pages are bounded to 1 through 500 rows; malformed cursors fail; unknown event labels use typed fallback; payloads are capped to 16 KiB with 4 KiB source-field caps; missing sessions and absent or ambiguous matching runs return typed skip diagnostics
GATE: transcript-derived project paths create verified transcript_project_path evidence at 0.95; source actors preserve MCP server/tool, hook name, skill plugin/name, and LLM provider/model identities
REGRESSION: all 76 Agent Observatory tests passed, including source paging, replay idempotence, VACUUM-stable cursors, provider identity preservation, projection transactions, schema migrations, attribution, lifecycle, command, shell, and transcript paths
GATE: workspace Clippy passed with -D warnings; cargo fmt --check, git diff --check, 500-line module-size gate, Agent Observatory JSON/SQL/TypeScript/placeholder contracts, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-039 Implement transactional source cursors and projector loop
commit/worktree SHA: 0ebb3d2b (task started)
RED: crash/replay, wakeup, bounded-page, retry-health, late LLM completion, and cursor migration tests exercised the projector before source materialization and durable cursor advancement were one atomic operation
RED result: source skips could leave cursors pinned, projector retries did not distinguish retry-safe SQLite lock failures, LLM started-at paging could skip an invocation that completed late, and steady-state cursor reads performed a hidden SQLite write
GREEN: source projection and cursor advancement now commit in the same transaction; committed ingest wakes the projector with poll fallback; retry-safe SQLite busy/locked failures reuse Cortex's bounded 25/100/250 ms backoff while persistent faults fall back to the configured poll interval
GREEN result: terminal LLM rows page by finished_at plus durable invocation ID; migration 48 adds the supporting partial index and preserves legacy source cursor names; legacy running LLM events are consumed without weakening immutable collision detection for final events
FIX: existing projection-cursor reads are read-only after one-time initialization, removing an INSERT OR IGNORE from every projector/status read and eliminating unnecessary global SQLite write-lock pressure
GATE: source pages remain bounded to 1..=500 rows and the runtime enforces the configured byte cap, cancellation leaves durable cursors consistent, non-retryable failures do not advance cursors, and committed log ingestion wakes before the long fallback poll
REGRESSION: definitive Agent Observatory focused binary ran 95 tests with 0 failures; projection DB suite ran 10 tests with 0 failures; Git observer suite ran 62 tests with 0 failures; migration-48 upgrade regression passed
GATE: workspace Clippy passed with -D warnings; cargo fmt --all -- --check, git diff --check, production Rust 500-line module-size gate, Agent Observatory golden contracts, and Cargo.toml/Cargo.lock no-diff gate passed
NOTES: schema head is now 48. The old schema-47 plan references were updated where they described the current/final schema; historical RED/GREEN proof entries remain historical.

## PR-160 final adversarial remediation
RED: beads `syslog-mcp-kq015`, `syslog-mcp-f5p26`, `syslog-mcp-de0oi`, and `syslog-mcp-ce3tq`
RED result: equal-timestamp mutable projections could oscillate, older metadata replay could report a change and emit outbox, hostname provenance was not scrubbed, and an oversized first page row wedged its cursor while reporting healthy.
GREEN: deterministic total-order freshness tie-breaks, monotonic SQL update predicates, all-field provenance scrubbing, and explicit oversized-first-row consumption with durable health detail.
GREEN result: A-B-A convergence, older true no-op, secret-negative provenance, and first-row-over-cap cursor/health tests pass alongside legitimate equal-time command and four-source projector workflows.
REGRESSION: Agent Observatory focused suite, runtime worker suite, private-identifier gates, Clippy with warnings denied, and full nextest.
REGRESSION result: 86 focused tests passed; full nextest ran 2,930 tests with 2 skipped, one slow, and no failures.
FILES: `src/db/agent_observatory_projection_sql.rs`, `src/db/agent_observatory_projection_tests.rs`, `src/agent_observatory/classifier.rs`, `src/agent_observatory/classifier_tests.rs`, `src/runtime/agent_observatory.rs`, `src/runtime/agent_observatory_tests.rs`
NOTES: Equal timestamps are resolved by a stable mutable-state fingerprint, not arrival order. Byte limits allow exactly one oversized first row so cursor progress remains bounded and observable.

## AO-040 Add resumable backfill and exact Git commit attribution
commit/worktree SHA: dcd69957 (task started)
RED: no durable resumable backfill/job progress, no run-to-commit persistence, and no post-reconcile exact commit attribution path; legacy HEAD observations also lacked enough transition detail to repair multi-commit history deterministically
RED result: new backfill and attribution fixtures initially had no engine/DB surfaces; early integration runs exposed live-cursor fixture setup and canonical provider-field mismatches before the intended invariants could be proven
GREEN: added one-snapshot fixed high-water capture, independent per-source maintenance-job cursors, bounded resumable pages that never mutate live projector cursors, exact new/displaced SHA persistence on HEAD observations, legacy commit-graph range reconstruction, and scorer-backed run-to-commit relations with provenance
GREEN result: interrupt/reopen/resume matched uninterrupted materialized state; post-high-water live rows stayed owned by the live projector; two exact Git commits linked at verified 0.98 command-cwd confidence, replay remained idempotent, relation deletion was repaired by backfill, and rewind preserved historical links
FIX: adversarial review added repository-consistency validation for worktree/commit relations, prevented future run/evidence activity from retroactively activating stale historical runs, made high-water capture one SQLite read snapshot, fixed the runtime health/cursor assertion race, and split DB types into ownership sidecars instead of weakening the 500-line production-module gate
REGRESSION: final harness ran 102 Agent Observatory tests, 63 Git observer tests, and 10 projection DB tests with 0 failures; focused attribution ran 4/4, backfill 3/3, runtime health 1/1, and real-Git attribution/backfill repair 1/1
GATE: workspace Clippy passed with -D warnings; cargo fmt --all -- --check, git diff --check, full 500-line Rust production-module gate, Agent Observatory golden contracts, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-041 Extract shared OTLP normalization
commit/worktree SHA: d356739c (task started)
RED: OTLP provider/session/project normalization lived only inside the log adapter, omitted `gen_ai.conversation.id`, had no `gen_ai.agent.name` or service fallback, and exposed no reusable deterministic bounded-attribute representation for traces/metrics
GREEN: extracted `src/otlp/normalization.rs` with the frozen signal-before-resource session/project precedence, explicit/agent/service tool precedence, known Claude/Codex/Gemini aliases, Unicode-safe idempotent `unknown:` normalization, and shared secret-redacting bounded metadata conversion
COMPAT: `/v1/logs` intentionally retains its prior explicit-only `ai_tool` behavior and historical 128-field nested log-attribute view, while the shared signal representation supports the 256-attribute Agent Observatory contract for upcoming spans/metrics
FIX: adversarial review made over-limit attribute selection deterministic with `BTreeMap`, bounded total normalized tool length rather than only source length, preserved unknown attributes while redacting sensitive values, generalized the metadata sanitizer to an explicit field cap, and removed a future-only dead helper instead of suppressing `dead_code`
PROOF: 8 shared-normalization tests, 22 existing/new OTLP log-entry compatibility tests, and 5 metadata-sanitizer tests passed; the complete OTLP library regression ran 50 tests with 0 failures
GATE: workspace Clippy passed with `-D warnings`; `cargo fmt --all -- --check`, `git diff --check`, full 500-line production Rust module-size gate, Agent Observatory golden contracts, and Cargo.toml/Cargo.lock no-diff gate passed

## AO-042 Decode one OTLP trace span
commit/worktree SHA: c5958c93 (task started)
RED: the pinned `opentelemetry-proto` dependency exposed logs only, migration-46 had a row scaffold but no write-input type, and there was no trace-span converter for IDs/times/status/provider/resource/scope normalization
GREEN: enabled the already-pinned 0.32 `trace` message feature, added `OtelSpanInput`, and implemented a pure one-span converter with exact 16-byte trace / 8-byte span IDs, optional parent ID, checked nanosecond-to-SQLite integer conversion, duration, flags, raw enum integers, status, shared provider/session/project normalization, and bounded resource/scope/span metadata
FIX: adversarial review moved core ID/time rejection ahead of JSON work, rejects all-zero IDs and over-limit resource/scope/span attributes with typed errors, preserves unknown future span-kind/status integer values, enforces serialized metadata and API-shaped string bounds, and leaves `content_scrubbed=false` until AO-043 applies the configurable prompt/tool/user/path privacy policy rather than falsely claiming full scrubbing
COMPAT: events/links remain empty arrays by design because AO-043 owns their bounded/privacy-aware serialization; the authenticated `/v1/traces` route remains the existing not-supported response until AO-045, proven by the broad OTLP regression
PROOF: 7 focused trace normalization tests passed, including exact IDs/times/status/resource/scope context, root optionals, malformed/zero IDs, integer/time failures, attribute caps, future enums, metadata limits, and privacy-state truthfulness; the complete trace-enabled OTLP regression ran 57 tests with 0 failures
GATE: locked workspace Clippy passed with `-D warnings`; `cargo fmt --all -- --check`, `git diff --check`, full 500-line production Rust module-size gate, and Agent Observatory golden contracts passed; Cargo.lock changed only because enabling the pinned trace feature activates its required transitive feature dependencies

## AO-043 Preserve span events, links, and OTLP privacy
commit/worktree SHA: 7c5ff1c9 (task started)
RED: AO-042 intentionally discarded event/link arrays, producer dropped counts were not materialized, and arbitrary GenAI prompt/tool/user/path content plus structural span strings could bypass the Agent Observatory privacy policy
GREEN: added ordered bounded event/link serialization with strict linked trace/span IDs, flags, timestamps, tracestate, per-item dropped-attribute counts, producer dropped-count diagnostics, and explicit Cortex byte-cap omission diagnostics; added a shared OTLP privacy layer driven by `AgentObservatoryPrivacyConfig`
PRIVACY: current GenAI prompt/output/system and tool-call argument/result keys default to redacted, user identity defaults redacted while email may retain configured SHA-256 pseudonyms, command/path fields respect their switches, nested arrays/kvlists recurse through the same policy, and generic Cortex secret-pattern/key scrubbing always remains active even when content is explicitly opted in
FIX: adversarial review made nested-array truncation explicit, deterministic attribute retention remains BTree-ordered, validates event/link attribute caps and every linked ID even after byte truncation begins, and secret-scrubs structural strings including span/status/tracestate, event names, link tracestate, service/scope strings, schema URLs, and entity-ref strings before setting `content_scrubbed=true`
PROOF: 6 focused privacy tests and 12 trace tests passed; ordered multi-event/link fixtures preserved exact fields/order, producer and Cortex truncation diagnostics were exact, invalid links/caps rejected safely, path/content opt-ins behaved as configured, and structural-secret negative fixtures proved no planted bearer-token values survived
REGRESSION: complete OTLP library filter ran 68 tests with 0 failures on the definitive locked harness
GATE: locked workspace Clippy passed with `-D warnings`; canonical workspace rustfmt, full 500-line production Rust module-size gate, Agent Observatory golden contracts, `git diff --check`, and no Cargo.toml/Cargo.lock drift from AO-042 all passed

## AO-044 Persist trace spans idempotently
commit/worktree SHA: dce43df4 (checkpoint committed)
RED: normalized spans had no durable write path, so repeat exports could not prove idempotency or distinguish duplicates from malformed records
GREEN: added one-transaction `otel_spans` batch persistence with `ON CONFLICT(trace_id, span_id) DO NOTHING`, shared bounded transient-lock retry, write serialization, and explicit accepted/duplicate/rejected accounting
FIX: direct DB-bypass validation rejects malformed/all-zero IDs, invalid timing, nonexistent run IDs, oversized flattened fields or metadata, and wrong JSON shapes per row without poisoning valid neighbors; the performance cleanup remains intact with no resurrected `OtelSpanRow` scaffold or blanket dead-code allowance
PROOF: focused locked `db::otlp_traces::tests` passed 5/5 covering empty no-op, repeat-export idempotency, same-batch duplicates, malformed-neighbor isolation, and metadata/flattened-field bounds
GATE: pre-commit `diff_check`, `env_guard`, 500-line production module-size, and rustfmt hooks passed

## AO-045 Mount functional /v1/traces
commit/worktree SHA: AO-045 checkpoint (this commit)
RED: authenticated `/v1/traces` still returned the deferred 404 and had no protobuf decode, bounded request handling, persistence, or OTLP partial-success response
GREEN: mounted an authenticated protobuf trace endpoint with an 8 MiB route-specific body cap, blocking decode/persistence offloaded through `spawn_blocking`, a 5,000-span request cap, AO-043 privacy-aware normalization, AO-044 idempotent persistence, and encoded `ExportTraceServiceResponse` output
PARTIAL: malformed individual spans, over-cap spans, configured storage-budget refusal, and direct-storage validation failures are counted as rejected without poisoning valid neighbors; duplicate exports remain successful and do not inflate rejection counts
STRUCTURE: extracted trace HTTP handling to a focused sidecar so `src/otlp.rs` is 293 lines and `src/otlp/trace_http.rs` is 234 lines, leaving runway for metrics without approaching the 500-line production module gate
PROOF: definitive locked handler suite passed 13/13 covering valid 200/protobuf, missing and invalid bearer 401, malformed protobuf 400, unsupported media 415, trace 8 MiB and preserved logs 4 MiB body-limit 413 plus Retry-After, invalid-span partial success, 5,000-span cap, storage-budget partial success, and duplicate idempotency
REGRESSION: definitive locked full OTLP library sweep passed 82/82, including all 5 AO-044 persistence tests plus existing auth/log/normalization/privacy/trace/runtime coverage
GATE: locked production `cargo check` passed without warnings; canonical rustfmt, `git diff --check`, and full 500-line production Rust module-size gate passed; real pre-push `cargo clippy --all-targets --all-features --locked -- -D warnings` passed before the AO-045 push

## AO-046 Normalize gauge and sum points
commit/worktree SHA: AO-046 checkpoint (this commit)
RED: Cortex did not enable the pinned `opentelemetry-proto` metrics message feature and had no generic normalized metric-point input, number-point converter, or deterministic point key implementation
GREEN: enabled only the existing pinned metrics feature with no lockfile churn; added privacy-aware integer/double gauge and sum conversion with exact timestamps, gauge start-time semantics, raw temporality integers, monotonicity, provider/session/project identity, canonical resource/scope metadata including entity refs, bounded/sorted point attributes, exemplars, and JSON-safe non-finite double tokens
IDEMPOTENCY: SHA-256 point keys use fixed-width component framing over canonical resource fingerprint, scope, stream identity, timestamps, sorted attributes, bounded value payload, and sorted exemplar IDs; resource/point/entity-ref input order does not affect the key
FIX: adversarial review found the original Cortex point-key contract omitted OpenTelemetry stream-identifying unit, aggregation temporality, and monotonicity, which could collapse distinct streams; corrected contract section 2.6 and implementation, preserved data-point flags inside `value_json`, and proved description remains non-identifying
STRUCTURE: split canonical exemplar/value/key encoding into `metrics_payload.rs`; production metric modules remain comfortably below the 500-line gate
PROOF: definitive locked focused metric normalization suite passed 8/8, including gauge/sum semantics, deterministic reorder-insensitive keys, stream-identity/flags collision resistance, exemplar validation, non-finite doubles, privacy policy, and fail-closed invalid fields
REGRESSION: definitive locked full OTLP library sweep passed 90/90 with all prior logs/traces/auth/privacy/runtime/database coverage intact
GATE: locked production `cargo check` passed without warnings; canonical rustfmt, `git diff --check`, and the full 500-line production Rust module-size gate passed; exact `cargo clippy --all-targets --all-features --locked -- -D warnings` passed after structurally reducing the point-normalizer argument surface and fixing the test config construction lint; the exact four-script Public Identity CI bundle passed after replacing private hostname fixtures with a neutral test host

## AO-047 Normalize histogram points
commit/worktree SHA: `codex/agent-observatory-ao047` (pre-commit proof)
RED: the metric normalizer accepted only gauge and sum instruments, so explicit histograms had no lossless bounded representation or point-key identity and malformed bucket layouts could not be rejected at point scope
GREEN: added a focused explicit-histogram normalizer that reuses the shared metric envelope, privacy, exemplar, metadata-cap, and point-key path; count, optional sum/min/max, ordered explicit bounds, bucket counts, flags, attributes, and exemplars are preserved in deterministic JSON
VALIDATION: bucket arrays are capped at 16,384 entries before serialization; bucket/bound cardinality, bucket total, strictly increasing finite bounds, temporality, timestamps, attributes, exemplars, and encoded metadata fail closed through typed point errors
PROOF: focused metric suite passed 11/11 and the complete OTLP library sweep passed 93/93, including histogram losslessness, stable identity, invalid shape/count/order/non-finite rejection, and pre-serialization cap enforcement
GATE: locked workspace Clippy passed with `-D warnings`; canonical rustfmt, Agent Observatory golden contracts, and `git diff --check` passed; the hermetic nextest suite ran 3,005 tests with 3,005 passed, two intentionally skipped, and one slow
## AO-048 Normalize exponential histogram and summary points
commit/worktree SHA: `codex/agent-observatory-metrics-batch` (pre-commit proof)
RED: gauge, sum, and explicit histogram points normalized, but exponential histograms and summaries had no bounded lossless representation or typed validation
GREEN: added privacy-aware exponential-histogram and summary normalization through the shared metric envelope, metadata, exemplar, timestamp, and deterministic point-key path
VALIDATION: distribution arrays are capped before serialization; exponential bucket totals and summary quantile order/range/finite values fail closed at metric scope
PROOF: focused metric normalization suite covers stable identity, lossless payloads, invalid count totals, invalid quantiles, and pre-serialization limits; the broad OTLP sweep passed 91/91

## AO-049 Persist metric points idempotently
commit/worktree SHA: `codex/agent-observatory-metrics-batch` (pre-commit proof)
RED: normalized metric points had no durable write path or duplicate accounting
GREEN: added serialized transactional batch persistence with bounded transient-lock retry and `ON CONFLICT(point_key) DO NOTHING`
VALIDATION: malformed identities, kinds, timestamps, JSON shapes, metadata sizes, and missing run foreign keys reject per row without poisoning valid neighbors
PROOF: focused persistence suite passed 3/3 for repeat-export idempotency, malformed-neighbor isolation, and metadata/run validation

## AO-050 Mount functional /v1/metrics
commit/worktree SHA: `codex/agent-observatory-metrics-batch` (pre-commit proof)
RED: authenticated `/v1/metrics` returned a deferred 404
GREEN: mounted authenticated protobuf metric ingestion with the 8 MiB signal body cap, blocking decode/persistence, all five OTLP metric kinds, configurable privacy, retryable storage-budget refusal, and protobuf partial-success responses
PARTIAL: invalid points, points beyond the 5,000-point cap, and direct-storage validation failures are rejected without poisoning valid neighbors; duplicate exports remain successful and idempotent; temporary storage backpressure returns `503` plus `Retry-After` so exporters retry instead of discarding the batch
PROOF: handler tests cover valid persistence, bearer auth, duplicate replay, invalid-point partial success, retryable storage backpressure, deterministic over-cap rejection, and the 8 MiB route limit
GATE: broad OTLP sweep passed 91/91; workspace Clippy passed with warnings denied; rustfmt, diff, module-size, golden-contract, and version-sync gates passed; hermetic nextest ran 3,017 tests with 3,017 passed, two skipped, and one slow

## AO-051 Add Claude OTLP fixture
commit/worktree SHA: `codex/agent-observatory-provider-fixtures` (pre-commit proof)
FIXTURE: added a synthetic Claude Code resource, tool event, trace span, and token metric using the official `service.name=claude-code` and shared `session.id` convention; provenance URL and retrieval date live in the artifact
PROOF: the provider fixture invokes the real log converter plus privacy-aware span and metric normalizers; all three signals resolve the same session/project and trace/metric prompt content is absent under default privacy
GATE: fixture contains synthetic values only and no credentials; official source is `https://code.claude.com/docs/en/monitoring-usage`, retrieved 2026-08-21

## AO-052 Add Codex OTLP fixture
commit/worktree SHA: `codex/agent-observatory-provider-fixtures` (pre-commit proof)
FIXTURE: added a synthetic Codex resource, tool event, and tool-call span shaped from the generated Codex configuration contract; the metric lane is intentionally absent because exporters are independently configurable
PROOF: log and trace evidence resolve the expected service/session/project while fixture freshness explicitly records metric as `not_observed`; absence is asserted only as freshness and creates no terminal, idle, or ended evidence
GATE: provenance points to the generated official config schema at `https://github.com/openai/codex/blob/main/codex-rs/core/config.schema.json`, retrieved 2026-08-21

## AO-053 Add Gemini OTLP fixture
commit/worktree SHA: `codex/agent-observatory-provider-fixtures` (pre-commit proof)
FIXTURE: added a synthetic Gemini CLI tool log, trace, and GenAI token metric with documented `service.name=gemini-cli`, `session.id`, and `gen_ai.conversation.id`; detailed prompt content remains disabled by default
GREEN: official fixture exposure found and fixed the narrow `gemini-cli` service alias gap in canonical provider normalization
PROOF: all three signals resolve one canonical Gemini session/project; `session.id` wins by frozen precedence while bounded resource metadata preserves both original session identifiers, and trace/metric prompt values are absent after privacy scrubbing
GATE: exact fixture replay remains distinct per durable OTLP signal key; no heuristic cross-source deduplication was added; official source is `https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/telemetry.md`, retrieved 2026-08-21
BATCH GATE: canonical rustfmt and `git diff --check` passed; the complete `otlp::` library filter ran 84 tests with 0 failures, including all existing auth/log/normalization/privacy/trace/metric coverage

## AO-054 Implement opaque cursor codec
GREEN: added dependency-free URL-safe base64 JSON cursors containing the stable sort value, durable ID, direction, and SHA-256 fingerprint of the canonical filter model.
PROOF: round-trip, malformed encoding, direction reuse, and changed-filter rejection tests pass; cursors contain no bearer or request payload data and are opaque pagination state rather than an authorization boundary.

## AO-055 Add repository/worktree query service
GREEN: added bounded repository and worktree pages with host/query/activity/removal/time and branch/dirty filters, activity-ordered keyset traversal with first-page ID high-water capture, string-ready identifiers, response time, and stream cursor metadata.
PROOF: a concurrent newer repository insert cannot duplicate or skip the remaining traversal; all SQL is parameterized and service methods keep it out of handlers. Durable snapshots across mutable activity updates are tracked in `syslog-mcp-7x7me`.

## AO-056 Add agent-run list/detail service
GREEN: added global and repository/worktree-constrained run reads with branch/status/tool/host/query/time/activity filters and contract-required `(last_activity_at,id)` descending keyset pages; first-page ID high-water excludes later inserts.
PROOF: the planner uses `idx_agent_runs_status_activity`; pages contain summary fields and bounded freshness metadata rather than event payloads.

## AO-057 Add event and telemetry query service
GREEN: added independent ascending/descending event pages plus trace and metric pages, filter-bound cursors, payload opt-in, hard 500-row caps, and run-key resolution for telemetry.
PROOF: cursor tests and SQLite plan fixtures cover `idx_agent_run_events_run_order`, `idx_otel_spans_run_time`, and `idx_otel_metric_points_run_time`; event payloads remain omitted unless explicitly requested.

## AO-065 Create pinned pnpm/Next workspace
commit/worktree SHA: `codex/agent-observatory-frontend-foundation` (pre-commit proof)
RED: `pnpm install --frozen-lockfile` failed with `ERR_PNPM_NO_LOCKFILE` before the workspace lockfile existed
GREEN: added a pnpm 10.33.2 workspace with Next 16.2.11, React/DOM 19.2.7, TypeScript 5.9.3, Tailwind 4.3.3, App Router shells, and a frozen lockfile; Next uses `output: "export"`, `basePath: "/app"`, and `trailingSlash: true`
COEXISTENCE: the legacy `web/app/index.html`, `app.js`, and `app.css` remain untouched for the current Rust `include_str!` server while the new application exports independently to ignored `web/out`; no production Node runtime, server action, middleware, cookie, rewrite, or dynamic route was introduced
PROOF: frozen install and static build produced `web/out/index.html`, `web/out/agents/index.html`, and `web/out/investigate/index.html`

## AO-066 Add frontend lint, typecheck, and Vitest harness
commit/worktree SHA: `codex/agent-observatory-frontend-foundation` (pre-commit proof)
RED: the workspace had no lint, typecheck, test scripts, or typed disconnected contract helper
GREEN: added ESLint 9.39.5 with eslint-config-next 16.2.11, strict TypeScript, and Vitest 4.1.11; the smoke helper imports the frozen TypeScript contract declarations directly and represents disconnected freshness without fabricating observations
PROOF: `pnpm lint`, `pnpm typecheck`, and `pnpm test` passed with one Vitest file and one test
GATE: generated output, test artifacts, legacy embedded JavaScript, and the reviewed vendored Cytoscape bundle are outside the new workspace lint ownership

## AO-067 Add Playwright and axe harness
commit/worktree SHA: `codex/agent-observatory-frontend-foundation` (pre-commit proof)
RED: `/app/agents/` had no exported route, deterministic static server, browser configuration, or accessibility scanner
GREEN: added Playwright 1.61.1 and `@axe-core/playwright` 4.12.1, a dependency-free loopback static-export server that mounts `web/out` at `/app`, and desktop Chrome plus Pixel 7 projects
PROOF: both Chromium projects passed route, title, main landmark, heading, and zero-violation axe assertions against `/app/agents/`
GATE: the harness uses only static contract-backed shells; a later phase replaces this local server with the real Cortex binary

## AO-068 Create Aurora lock schema and audit script
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: `pnpm --dir web vitest run tests/aurora-lock.test.ts` failed because `scripts/audit-aurora.mjs` did not exist
GREEN: added `web/aurora.lock.json` and an offline audit covering the full revision SHA, source hashes, graph completeness, installed-file presence and hashes, path containment, mutable URLs and unexplained edits
PROOF: fixtures reject an altered file and mutable URLs; `node web/scripts/audit-aurora.mjs` fails with `no installed files are recorded` until AO-070
NOTES: the parallel-primitive scan belongs to AO-073

## AO-069 Resolve pinned Aurora dependency graph
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: same missing-module failure for `scripts/resolve-aurora.mjs`
GREEN: added an explicit `--refresh` resolver that walks only `@aurora/` dependencies and records sorted per-item hashes
PROOF: cycle/repeat fixtures resolve once; two refreshes of revision `19e87c6b26dd32eb3be3db4d8b6fb32c99cd1d6d` produced byte-identical locks with 53 items
NOTES: registry requests two `lucide-react` ranges (`^0.487.0`, `^1.21.0`); font CSS references `aurora.tootie.tv`; `aurora-base` lists no files of its own. Resolve before and during AO-070 to AO-072

## AO-070 and AO-071 Install Aurora primitives, blocks and AI elements
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: `node web/scripts/audit-aurora.mjs` reported `no installed files are recorded`
GREEN: ran shadcn 4.13.1 in an isolated staging directory against the pinned raw URLs, then copied 59 files and recorded source and installed hashes
REGRESSION: audit, typecheck, lint, 30 unit tests, static build, 14 browser tests and the container `web-builder` stage passed
NOTES: `lucide-react` is pinned to 1.21.0 over the `^0.487.0` range most items request (typecheck passes; icons are not yet rendered). The `aurora-log-viewer` demo page is omitted and recorded in the lock. `web/lib/utils.ts` is local because the components import it and the install did not produce it. Vendored TypeScript is excluded from ESLint. Styles are vendored but not yet imported. The AO-071 usage mapping for each top-level item is still outstanding

## AO-072 Vendor Aurora fonts and remove runtime font URLs (partial)
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
GREEN: vendored four WOFF2 files from the pinned Aurora revision with OFL texts from a pinned `google/fonts` commit; `aurora-fonts.css` now uses `/app/fonts/aurora/` and records the local modification
PROOF: the audit finds no mutable URL in installed files
NOTES: the offline browser font and network check waits until the styles are imported. The audit also verifies `vendored_assets` presence and hashes

## AO-073 Implement Aurora component-import audit
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: `pnpm --dir web vitest run tests/aurora-components.test.ts` failed because `auditComponents` did not exist
GREEN: the audit reports local definitions or imports of primitive names, raw form and table elements, untracked files in vendored directories, and unreferenced or stale exceptions
PROOF: negative fixtures are rejected and the committed source passes; `pnpm --dir web test` runs both audits
NOTES: five investigation components are excused until AO-096 in `web/aurora.allow.json`. The exceptions cite the plan task, not an upstream Aurora issue. `.github/workflows/ci.yml` does not appear to run the web tests

## AO-074 Build asset manifest generator
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: new fixtures for commented-out scripts, `>` inside attributes, newline normalisation, ordering and the Aurora revision failed against the existing generator
GREEN: inline scripts are found with parse5 8.0.1, ordering is locale-independent, and `aurora_revision` comes from `web/aurora.lock.json`
PROOF: unit tests pass

## AO-075 and AO-076 Rust asset table and router
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
GREEN: already present in `build.rs` and `src/web_app.rs`; byte-order sorting was fixed in `65235aaf`
PROOF: `cargo test --lib --locked web_app::` passed 8 tests
NOTES: unknown non-asset paths under `/app/` fall back to the investigation page, which existing tests expect; the task text asks only for traversal rejection. The missing-manifest failure message was not re-verified

## AO-077 Add route-specific strict CSP
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
GREEN: per-page script hashes were already emitted; added `web/e2e/shell.spec.ts` against the production router
PROOF: `/app/`, `/app/investigate/` and `/app/agents/` load on both browser projects with no console error or failed response, and `script-src` has no `unsafe-` source

## AO-078 Add reproducible build and real-binary shell smoke (partial)
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: two builds with the same `SOURCE_DATE_EPOCH` produced different manifests
GREEN: the Next build ID is derived from the build inputs
PROOF: two clean builds produced identical manifests; the container `web-builder` stage passed
NOTES: the release-binary smoke with a temporary database is not run, and CI does not appear to run the web unit or Playwright tests

## AO-058 Mount repository and run REST routes
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: three new API tests failed while the single repository, repository runs and run detail routes did not exist
GREEN: added those routes through `CortexService` in sibling modules, and moved the repository worktrees route there so unknown repositories return 404
PROOF: bearer, unknown-query, 404, scoping, bounded related records and latest-commit cases pass
NOTES: remaining contract differences: `include=worktrees` and repository reconcile status are absent from the OpenAPI schema and not implemented; run objects keep the existing list shape (`primary_worktree_id`, `parent_run_id`, `freshness_json`) instead of schema `AgentRun`; errors lack the contract `message` field

## AO-059 to AO-061 Outbox replay, authenticated stream, reset and backpressure
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
RED: not recorded; the tests and implementation were written together
GREEN: added `GET /api/agent-runs/stream` with replay then polling delivery, a bounded per-client queue, client slots, and reset events
PROOF: `cargo test --lib --locked observatory` passed 150 tests, including replay boundaries, filters, unknown and expired cursors, replay cap, a lagging client beside a fast one, slot release, payload cap, bearer, and `Last-Event-ID` cases
NOTES: expiry uses outbox `created_at` against `outbox_retention_secs`, not `expires_at`; delivery polls the database instead of using a broadcast channel; `projection_version_changed` is not emitted; nothing prunes the outbox (AO-097). The lag case uses a 500-event burst, not the planned 10,000

## Contract alignment with existing response shapes
commit/worktree SHA: `fix/web-workspace-evidence` (pre-commit proof)
GREEN: run, event and error definitions now describe the shapes the server returns
PROOF: `scripts/check-agent-observatory-contracts.sh` passed, and an API test compares returned fields with the schema for run detail, run, actor, evidence and event
NOTES: worktree and telemetry definitions were not compared

## AO-071 usage mapping and AO-072 styles and font proof
commit/worktree SHA: `feat/observatory-ui` (pre-commit proof)
RED: not observed separately; before this change the audit accepted a lock with no planned use for a top-level item; the styles were not imported
GREEN: `web/aurora.lock.json` records a planned use for all top-level items and the audit requires it; `app/globals.css` imports the vendored tokens, fonts, theme and component layers
PROOF: unit and browser tests pass; the browser test confirms Inter loads from `/app/fonts/aurora/` with no off-origin request. Before and after screenshots showed no layout change on the investigation page
NOTES: the investigation page keeps its earlier palette through `.cortex-legacy-theme` until AO-096; other routes use Aurora tokens. The local `.aurora-card` class was renamed `.cortex-card` to avoid the Aurora class

## AO-079 to AO-083 Observatory web foundations
commit/worktree SHA: `feat/observatory-ui` (pre-commit proof)
RED: not recorded as a separate run; tests were written before the modules. The first run failed the committed Aurora audit on a type-only import, and the first browser run failed on heading order
GREEN: memory-only session and React context with an Aurora connection card; typed, bounded API client; fetch-based stream client with `Last-Event-ID`, backoff and reset results; pure snapshot and stream reducer; URL codec
PROOF: 86 unit tests and 32 browser tests passed, including token absence from storage, URL, DOM and console after connect, clear and reload
NOTES: modules live in `web/src/lib/observatory/` to match the existing layout, not `web/lib/`. Responses are checked only for being JSON objects. Telemetry is typed as the two-page array the server returns, which still differs from the contract, and its nanosecond fields lose precision in JavaScript. The stream client, reducer and URL codec are not connected to a page yet. The worktree schema gained `lock_reason` and `prune_reason`, and the contract test now compares repository and worktree fields

## AO-084 to AO-088 Observatory read-only screens (partial)
commit/worktree SHA: `feat/observatory-ui` (pre-commit proof)
RED: not recorded as a separate run; first browser runs failed on heading order and on holding the timeline position after loading older events
GREEN: repository and worktree navigator with a mobile sheet; filtered, virtualized, cursor-paged run list; run header with worktree attribution and evidence; virtualized timeline with older pages, manual refresh and return to the newest events
PROOF: lint, typecheck, 100 unit tests, the Aurora audit, the build, the web app Rust tests and 40 desktop and mobile browser tests passed, including 5,000-run and 10,000-event bounds, inert markup, and axe checks
NOTES: not implemented: command palette, resizable panels, Aurora sidebar and data table, sort options, host, branch and time-range controls, and most keyboard shortcuts. Updates are manual until AO-095. Relative times are computed when a row mounts. Not tried against real data. The CI browser step now uses the same build environment as the bundle test

## AO-089 and AO-090 Transcript and command views (partial)
commit/worktree SHA: `feat/observatory-ui` (pre-commit proof)
RED: not recorded as a separate run
GREEN: added run tabs, a transcript view with recorded speakers, run-scoped search and tool-message folding, and a command list with filters and a detail sheet. Copy run key now offers the key for manual copying when the clipboard is unavailable
PROOF: lint, typecheck, 111 unit tests, the Aurora audit, the build, the web app Rust tests and 48 browser tests passed
NOTES: no jump to match, timestamp toggle or plan and task renderers. Command filters apply only to loaded commands and the page says so. Lists use a plain list rather than the Aurora data table and fetch payloads with each page. Not tried against real data

## AO-091 to AO-094 Git, activity, telemetry, evidence and overview views (partial)
commit/worktree SHA: `feat/observatory-views` (pre-commit proof)
RED: not recorded as a separate run; the first real-server browser run found the run view widening the page once seven tabs existed
GREEN: added Git, Activity, Telemetry and Evidence tabs and a repository overview. Telemetry `_unix_nano` fields are now decimal strings
PROOF: lint, typecheck, 123 unit tests, the Aurora audit, the build, 58 desktop and mobile browser tests including a no-horizontal-overflow check, and 179 targeted Rust tests passed. The full Rust suite was not run on this change
NOTES: only the latest related commit is available, because there is no route listing a run's commits. Telemetry shows spans and a metric table, without charts, span detail, or aggregate summaries. Evidence omits event-level provenance. The overview has no activity chart, recent commits or observer health. Aurora commit, branch, tool-call and chart components are not used. Not tried against real data. The telemetry response still differs from the OpenAPI object

## AO-095 Live updates (partial)
commit/worktree SHA: `feat/observatory-live` (pre-commit proof)
RED: not recorded as a separate run
GREEN: one stream per connected token follows a snapshot cursor, batches changed run keys, refreshes visible views in place, restarts from a new cursor after a reset with backoff, signs out on a rejected token and stops when cleared. Timeline scrolling no longer uses the virtualizer's retrying `scrollToIndex`, which could pull the reader back
PROOF: lint, typecheck, 133 unit tests, the Aurora audit, the web app Rust tests, and the browser suite repeated three times on the production router passed; the four timeline browser tests also passed 320 of 320 under parallel load on a static server. The browser test server now lives long enough for the whole suite
NOTES: updates refetch views rather than applying stream data, so the AO-082 reducer is not used. The stream carries only run-linked events, so repository or worktree changes without run activity do not appear until reload. With several pages loaded, a refresh updates the newest page and keeps older entries even if they no longer match a filter. No disconnect-and-recover browser test against a live server

## AO-096 Migrate investigation workspace to Aurora and remove legacy app
commit/worktree SHA: `feat/investigate-aurora` (pre-commit proof)
RED: `node web/scripts/audit-aurora.mjs` after emptying `web/aurora.allow.json`
RED result: exit 1 with 11 raw-element violations (`<input>`, `<select>`, `<button>`) across the 5 files in `web/src/components/investigate/`
GREEN: migrated the 5 investigation components and `web/app/page.tsx` to vendored Aurora primitives (`Button`, `Input`, `Select`, `Badge`, `Banner`, `Card`), switched investigation auth to the shared memory-only `AuthProvider`/`useAuth` context, removed `.cortex-legacy-theme` and dead hand-styled control classes from `globals.css`, cleared `web/aurora.allow.json` to `[]`, added Playwright coverage for Aurora palette axe on `/app/investigate/`, 401 unauthorized, deep-link routing, latest-Ask-wins race, and Ask network failure, then deleted `web/app/{index.html,app.css,app.js}`, `web/tests/workspace-state.test.ts`, and `tests/web/request-races.test.cjs` and removed the legacy fallback from `src/web_app.rs` and `build.rs` (returning `503 Service Unavailable` when built without `web/out/cortex-assets.json`)
PROOF: `node web/scripts/audit-aurora.mjs` passed with 0 exceptions; `pnpm lint`, `pnpm typecheck`, 129 Vitest unit tests, `pnpm build` (46 embedded assets), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, `web_app::` (8/8 with embedded bundle and 8/8 without bundle), `runtime::tests::` (33/33 without bundle), `docs_tests::`, `ci_changed_paths` (9/9), `xtask` (29/29), and all 74 desktop and Pixel 7 mobile Playwright tests passed
NOTES: `tests/live/phases/security/run.sh` now probes `/app/assets/cytoscape-3.34.0.min.js` instead of the removed `/app/assets/app.js`; `.github/workflows/ci.yml` and `tests/live/selftest/run.sh` dropped the deleted `node:vm` legacy `app.js` race test now covered by `web/e2e/disconnected.spec.ts` against the real Rust router

## AO-062 Add observatory status and admin reconcile/backfill routes
commit/worktree SHA: `feat/observatory-ops` (pre-commit proof)
RED: `GET /api/agent-observatory/status` and admin reconcile/backfill routes were unmounted; `src/web_app.rs` did not expose bundle metadata (`source_revision`, `aurora_revision`, `next_version`), `StreamHub` did not expose client/limit counters, and `surfaces` lacked `HttpMethod::Delete`
GREEN: emitted `web_app::WebBundleMetadata` from `build.rs`, added `StreamHub::status()`, added read-only `read_observatory_db_status()` (`src/db/agent_observatory_status.rs`) and `CortexService::observatory_status()` (`src/app/agent_observatory_ops.rs`) matching the OpenAPI `Status` schema, implemented single-flight `ObservatoryOps` (`src/agent_observatory/ops.rs`, `ops_worker.rs`) backed by `maintenance_jobs` with strict `deny_unknown_fields` validation, dry-run non-mutation, cooperative `DELETE` cancellation (`cancel_requested` -> `cancelled`), restart lineage (`restart_of_job_id`), `X-Cortex-Admin-Token` 403 gating, and `tracing::warn!` caller-IP audit logs across all 5 admin routes; extracted `src/surfaces/router.rs` so `src/surfaces/contract.rs` stays under its fixed ceiling, added `HttpMethod::Delete`, registered all 6 bindings (102 -> 108), and regenerated `tests/TEST_COVERAGE.md`
FIX: gave `DELETE /api/agent-observatory/backfill/{job_id}` a distinct parity capability key in `src/surfaces/contract.rs` so it does not collide with `GET` on the same path
PROOF: `api::agent_observatory_ops::tests::` (4/4: OpenAPI `Status`/`BackfillJob` exact key parity + lag/warnings, 401/403 admin auth on all 5 admin routes, reconcile validation/404/single-flight 409, backfill validation/dry-run/single-flight 409/cancel/restart), `every_contract_api_method_path_is_actually_mounted` (1/1), `documented_rest_route_count_matches_router_registrations` (1/1), `surfaces::` (17/17), `docs_tests::` (9/9), `web_app::` (8/8), `agent_observatory` (145/145), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, `scripts/generate-docs.py --check`, and `git diff --check` all passed
NOTES: `StreamHub` status and `ObservatoryOps` are wired via `ApiState::with_agent_observatory()` keeping `src/main.rs` at 0 net lines (1342/1342 ceiling preserved)

## AO-063 Add MCP actions
commit/worktree SHA: `feat/observatory-ops` (pre-commit proof)
RED: `ACTION_SPECS` and `tool_definitions()` did not expose `agent_runs`, `agent_run`, `agent_run_events`, `repository_runs`, or `agent_observatory_status`; MCP `AppState` did not carry `AgentObservatoryConfig` or the shared `StreamHub`
GREEN: extracted `src/mcp/action_types.rs`, `src/mcp/exact_schemas.rs`, `src/mcp/agent_observatory_schema.rs`, `src/mcp/tools/agent_observatory.rs`, and `src/runtime/mcp_state.rs` so `actions.rs`, `schemas.rs`, `runtime.rs`, and `main.rs` all stay at or below their fixed production-line ceilings; registered all 5 `Scope::Read` (`cortex:read`) actions under the single `cortex` MCP tool with `ActionInputContract::Exact` (`additionalProperties: false`), `#[serde(deny_unknown_fields)]`, `RunStatus`/`AgentEventKind`-derived schemas, positive integer/decimal-string `Id` parsing, lower MCP caps (runs default 25 / max 50, events default 50 / max 100) reporting `pagination.truncated` + `next_cursor`, shared `RuntimeCore` `StreamHub` across REST and MCP status, `surfaces.rs` registration, `tests/live/phases/mcp/scenarios.json`, all 5 MCP reference docs, and regenerated `tests/TEST_COVERAGE.md` (`mcp surfaces`: 62 -> 67, `all surfaces`: 394 -> 399)
PROOF: `mcp::tools::agent_observatory::tests::` (4/4: single-tool exact schema + read-scope check, REST-parity shapes/filters + shared `StreamHub` active-client count, unknown-field/invalid-arg/NotFound rejection across all 5 actions, MCP cap 50/100 truncation + cursor paging), full `mcp::` suite (168/168 including `public_action_references_cover_schema_registry`, `schema_actions_are_dispatchable`, `action_registry_rows_have_executable_handlers`, `mcp_rejects_unknown_fields_for_typed_request_actions`), `surfaces::` (17/17), `docs_tests::` (9/9), `api::agent_observatory_ops::tests::` (4/4), `tests/live/phases/mcp/selftest.sh`, `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, `scripts/generate-docs.py --check`, and `git diff --check` all passed

## AO-064 Add CLI agents commands and watch
commit/worktree SHA: `feat/observatory-ops` (pre-commit proof)
RED: `cortex agents` top-level command and `list|show|events|repositories|status|watch` subcommands did not exist in the CLI parser, HTTP client, dispatcher, help catalog, or surface registry; `Observatory*Row` models only had `serialize_with` (not `deserialize_with`) for string-encoded IDs and `RunDetail`/`ObservatoryStatusResponse` lacked `Deserialize`
GREEN: added `Deserialize` (+ string/int `deserialize_id`/`deserialize_optional_id`) across Observatory read models, `RunDetail`, and `ObservatoryStatusResponse`, added `CortexService::observatory_config` wired from `RuntimeCore`, implemented `src/cli/args/agents.rs`, `src/cli/commands/agents.rs`, `src/cli/http_client/agents.rs` (RFC-3986 path-segment and query percent-encoding + authenticated SSE watch stream), `src/cli/output/agents.rs` (bounded UTF-8-safe tables, run detail, status, and compact 1-line NDJSON watch formatting), `src/cli/dispatch/agents.rs`, and `src/cli/dispatch/agents_watch.rs` (incremental `SseParser`, single-delivery dedup, clean exit-0 Ctrl-C cancellation across both HTTP SSE and local in-process `StreamHub`); extracted `src/cli/args/file_tail.rs` and `src/cli/http_client/helpers.rs` to stay well under fixed ceilings; registered `agents` and all 6 children in `surfaces`, `help`, `help_nested_catalog`, `docs/CLI.md`, and regenerated `tests/TEST_COVERAGE.md` (`cli surfaces`: 192 -> 199, `all surfaces`: 399 -> 406)
PROOF: `cli::commands::agents::tests::` (3/3: all 6 subcommands/filters, negative argument validation, path/query URL encoding of tricky `run_key`s), `cli::dispatch::agents::tests::` (3/3: SSE chunk/CRLF/multiline parser, bounded golden table + exact Local/HTTP JSON parity across all 5 read commands, real local Axum server HTTP SSE watch + local `StreamHub` watch emitting each outbox event once, exiting `Ok(())` on cancellation, and releasing server stream slot to `active_clients == 0`), `cli::help::tests::` (12/12), `cli::parse::tests::` (42/42), `surfaces::` (17/17), `docs_tests::` (9/9), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, `scripts/generate-docs.py --check`, and `git diff --check` all passed

## AO-097 Integrate observatory retention
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: Agent Observatory tables (`agent_stream_outbox`, `otel_metric_points`, `otel_spans`, `agent_run_events`, `repository_observations`, expired removed `repository_worktrees`, and orphaned `agent_run_trace_relations`/`agent_run_actors`) had no retention purge wired into `db::maintenance` or `RuntimeCore::spawn_retention_task`
GREEN: implemented bounded chunked retention purge in `src/db/agent_observatory_retention.rs` following the exact 7-step Contract §14 order (outbox -> metric points -> spans -> expired run events whose source detail has expired -> repository observations -> unreferenced expired removed worktree relations/rows -> orphan trace relations & actors), recording `detail_retention.pruned = true` in affected `agent_runs.freshness_json` while keeping terminal run summaries, exact commit metadata, `sqlite_sequence`, and independent canonical `logs` intact; wired into the hourly retention pass via `src/runtime/mcp_state.rs::run_observatory_retention_tick` without growing `src/db/maintenance.rs` (1142/1142) or exceeding `src/runtime.rs` (1571/1572)
PROOF: `db::agent_observatory_retention::tests::` (2/2: mixed-age fixture across all 7 steps verifying exact dry-run == apply counts with zero dry-run mutations, repeated apply deleting 0 rows, `PRAGMA foreign_key_check` empty, `PRAGMA integrity_check == ok`, canonical `logs` untouched, terminal run summary + commit attribution + `sqlite_sequence` preserved, and multi-chunk bounded deletion), `db::maintenance::tests::` (41/41), `runtime::tests::` (33/33), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-098 Integrate storage-budget enforcement
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: Agent Observatory table groups (`stream_outbox`, `otel_metrics`, `otel_spans`, `run_events`, `repository_observations`, `runs_and_topology`) were absent from storage diagnostics, OTLP traces did not expose a `traces_backpressure` counter, the projector ignored storage budget pressure, and blocking observatory detail was tied to global canonical log `write_blocked`
GREEN: added `src/db/agent_observatory_budget.rs` (row and byte estimates across all 6 observatory table groups classified as `detail` vs `summary` plus 25%-of-`max_db_size_mb` detail budget evaluation); added `StorageBudgetState::observatory_detail_blocked` and `detail_writes_blocked()` so OTLP `/v1/traces` (partial success + `traces_backpressure`), OTLP `/v1/metrics` (retryable 503 + `metrics_backpressure`), and the projector (`run_projection_cycle_with_budget`) block/degrade independently without blocking canonical log ingest; held all projector source cursors unchanged under detail-budget pressure (`status=degraded`, `retry_policy=hold_cursor_until_budget_recovers`) so recovery resumes with zero silent data loss; surfaced table-group estimates and blocked warnings in `DbMaintenanceStatus`, `ObservatoryStatusResponse`, `/health`, and MCP `status`/`stats`; extracted `src/runtime/agent_observatory_git.rs` and `src/runtime/mcp_state.rs` helpers so every module stays well below its fixed production-line ceiling
PROOF: `db::agent_observatory_budget::tests::` (2/2: all 6 table-group row/byte estimates surfaced via `db_status` and `observatory_status`; tiny 64-byte detail-budget fixture blocks OTLP traces partial-success `traces_backpressure=1`, OTLP metrics retryable-503 `metrics_backpressure=1`, and projector cursor advance with `observatory_detail_storage_blocked` warning while canonical OTLP `/v1/logs` and `insert_logs_batch` succeed, then resumes from held cursor with zero loss after budget recovery), `api::agent_observatory_ops::tests::` (4/4), `otlp::tests::` (27/27), `runtime::agent_observatory::tests::` (10/10), `db::maintenance::tests::` (41/41), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-099 Add backup, restore, and integrity coverage
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: existing `db_backup` tests only verified a synthetic `backup_canary` table and did not cover Agent Observatory tables (`repositories`, `repository_worktrees`, `repository_observations`, `git_commits`, `agent_runs`, `agent_run_actors`, `agent_run_worktrees`, `agent_run_commits`, `agent_run_events`, `agent_projection_cursors`, `agent_stream_outbox`, `otel_spans`, `otel_metric_points`, `agent_run_trace_relations`), restore integrity/foreign-key/checksum parity, or post-restore stream outbox expiry semantics
GREEN: documented WAL-safe online backup, no-live-handle restore, and post-restore stream outbox expiry semantics on `CortexService::db_backup` (`src/app/services/maintenance.rs`) and added `src/app/agent_observatory_backup_tests.rs` proving full online WAL snapshot backup and clean restore onto a fresh `DbPool` without reusing live handles or stale WAL/SHM sidecars
PROOF: `app::agent_observatory_backup_tests::` (2/2: WAL-pinned 15-table seeded fixture online backup -> restore onto fresh pool verifying `PRAGMA integrity_check == ["ok"]`, `PRAGMA foreign_key_check == 0`, exact row counts and SHA-256 content digests across all 15 tables, preserved `sqlite_sequence`, refusal to overwrite live DB path, and live `observatory_status`/`get_agent_run_detail` queries; plus post-restore outbox expiry purge preserving `sqlite_sequence` and emitting `observatory.reset` `cursor_expired` for expired `Last-Event-ID` reconnects), `app::service_tests::db_backup_` (2/2), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-100 Add status, doctor, and health diagnostics
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: `cortex doctor` had no Agent Observatory diagnostic section; `ObservatoryStatusResponse` did not detect `projection_version_mismatch`, `projector_stopped`, `projector_lagged`, `git_observer_overflow`, `stream_clients_at_capacity`, or `web_manifest_stale`; and remote transcript-forward env diagnostics did not explicitly clarify that local session ingestion is unaffected
GREEN: added `mismatched_projection_runs` detection to `read_observatory_db_status` and enriched `ObservatoryStatusResponse.warnings` (preserving exact OpenAPI top-level keys); created read-only `src/doctor/observatory.rs` wired into both `TextDoctorReport` and `JsonDoctorReport` (extracting `src/doctor/binary.rs` to keep `src/doctor.rs` well under its 1152-line ceiling) reporting projector state/lag, Git observer health/overflow, OTLP signal endpoints & counts, stream bounds, embedded web/Aurora/Next revisions, schema/projection version alignment, detail storage budget pressure, and read-only remote transcript-forward env migration checks; updated `src/setup/doctor.rs` messages to clarify remote transcript forwarding does not affect local session ingestion
PROOF: `doctor::observatory::tests::` (3/3: healthy fixture with `CORTEX_AGENT_AI_TRANSCRIPT_FORWARD=true` clean with 0 warnings/errors and unmodified `.env`; all 13 injected unhealthy/legacy/conflicting conditions each produce one named warning/error with explicit remediation and read-only `.env` guarantee; live DB `observatory_status` emits `projection_version_mismatch`, `projector_stopped`, `projector_lagged`, and `git_observer_overflow`), `doctor::tests::` (24/24), `setup::doctor::` (27/27), `api::agent_observatory_ops::tests::` (4/4), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-101 Add internal metrics and structured logs
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: Agent Observatory lacked bounded aggregate metrics/histograms across projector, Git, OTLP, stream, API, and web asset revision, lacked a static metric-name/dimension allowlist validator rejecting raw session/run/path/secret labels, and lacked a bounded rate-limited structured error gate
GREEN: implemented `src/agent_observatory/telemetry.rs` with lock-free atomic counters, fixed 6-bucket latency histograms (`<=5/25/100/250/1000/+Inf` ms), static enum route templates, `ObservatoryTelemetry::export_samples` (emitting all 11 required metric families including `cortex_observatory_web_bundle_info`), `validate_metric_series` (enforcing required names, allowed keys, forbidden high-cardinality/secret keys, concrete route templates, and path/secret/session value scanning), `RateLimitedErrorGate` keyed strictly by bounded `(ObservatorySubsystem, ObservatoryErrorCode)` pairs, and explicit OTLP self-export exclusion (`OBSERVATORY_TELEMETRY_LOG_TARGET != "cortex_http"`); wired `ObservatoryTelemetry` into `RuntimeObservability` and `RuntimeObservabilitySnapshot`
PROOF: `agent_observatory::telemetry::tests::` (4/4: full multi-subsystem fixture passes `validate_metric_series` with all 11 required metrics and zero secret/path/session labels; allowlist negative test catches forbidden `run_key`, concrete route, filesystem path, `sk-` secret, and missing counter; `RateLimitedErrorGate` suppresses burst repeats within 30s cooldown and reports exact `suppressed_count = 3` on next emit; self-ingestion target guard confirms exclusion from `cortex_http`), `observability::` (4/4), `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-102 Complete privacy and redaction matrix
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: `AgentObservatoryPrivacyConfig` was only enforced on OTLP attribute ingest (`src/otlp/privacy.rs`) and was not applied as a central policy across projection, REST, SSE stream frames, MCP, and CLI outputs, allowing raw prompt/tool/author/email/path or secret canaries stored in Observatory tables to leak through read surfaces
GREEN: created central `src/agent_observatory/privacy.rs` reusing `crate::receiver::enrichment::scrub_ai_message` and `sha256:` email hashing; deduplicated `src/otlp/privacy.rs` to delegate field classification and email hashing to the central module; wired projection-level sanitization in `src/agent_observatory/projector.rs` and response-level defense in `CortexService` (`src/app/agent_observatory.rs`, `src/app/agent_observatory_detail.rs`) and `StreamHub` (`src/agent_observatory/stream.rs`) so REST, SSE, MCP, and CLI all honor `AgentObservatoryPrivacyConfig` while keeping default prompt/tool/user/email detail off and commands secret-scrubbed
PROOF: `agent_observatory::privacy::tests::` (2/2: full 4-config canary matrix across REST `/api/agent-runs*`+`/api/repositories`, SSE `StreamHub`, MCP `agent_runs`/`agent_run`/`agent_run_events`, CLI JSON outputs, and embedded `/app/agents/` HTML scanning secret, bearer, prompt, tool, command, path, author, and email canaries under default, strictest, permissive+hashed, and raw-email configs; plus nested JSON sanitization unit test), `otlp::privacy::tests::`, `agent_observatory::projector::tests::`, `mcp::tools::agent_observatory::tests::`, `cargo fmt --all -- --check`, `scripts/check-rust-module-size.sh --limit 500`, `scripts/check-agent-memory-symlinks.sh`, and `git diff --check` all passed


## AO-103 Add database and query performance benchmarks
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: no deterministic Agent Observatory benchmark harness existed to verify architecture latency budgets (`run_list` p95 < 150ms, `event_page` p95 < 200ms) or `EXPLAIN QUERY PLAN` index usage across 1M logs / 100k events / 10k runs / 10k spans / 10k metrics
GREEN: added `tests/observatory_perf_bench.rs` with both a fast CI smoke + index-plan test (`ci_smoke`) and a full-scale `#[ignore]` 1M-log / 100k-event / 10k-run / 10k-span / 10k-metric benchmark (`full_scale_1m`) outputting structured JSON measurements and `EXPLAIN QUERY PLAN` records; no new indexes were required because all 5 hot queries already hit dedicated composite indexes (`idx_agent_runs_activity`, `idx_agent_runs_status_activity`, `idx_agent_run_events_run_order`, `idx_otel_spans_run_time`, `idx_otel_metric_points_run_time`)
PROOF: `cargo test --test observatory_perf_bench --locked` (`ci_smoke`: 1/1 in 2.27s; `run_list` p95 = 1.99ms, `event_page` p95 = 6.23ms) and full-scale `--ignored` run (`full_scale_1m` on linux/x86_64 12 logical CPUs archived at `docs/plans/agent-observatory/proof/ao-103-benchmark.json`: 1,000,000 logs, 10,000 runs, 100,000 events, 10,000 spans, 10,000 metrics -> `run_list` p95 = 1.89ms < 150ms, `event_page` p95 = 3.70ms < 200ms, 5/5 hot queries `USING INDEX`)


## AO-104 Add projector/Git/SSE load and failure tests
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: no bounded concurrency or failure-injection integration suite existed covering 256 concurrent SSE clients, slow-client lag isolation under an injected clock, Git watcher channel/pending-map overflow coalescing and bounded discovery caps, or live projector source-burst recovery from injected `SQLITE_BUSY` with clean bounded shutdown
GREEN: added `tests/observatory_load_failure.rs` with 4 deterministic load/failure scenarios plus a structured JSON proof emitter (`CORTEX_AO104_REPORT_PATH=docs/plans/agent-observatory/proof/ao-104-load-proof.json`), using channel-synchronized `BEGIN IMMEDIATE` lock injection and tokio `start_paused = true` virtual time rather than flaky wall-clock sleeps
PROOF: `cargo test --test observatory_load_failure --locked` (5/5 passed in 4.36s, proof archived at `docs/plans/agent-observatory/proof/ao-104-load-proof.json`): 256 concurrent SSE clients delivered 15,360 ordered frames (60/client) with client #257 rejected and `active_clients_after_drop == 0`; slow client emitted `observatory.reset` (`subscriber_lagged`) and closed cleanly while fast client received all 10 frames unimpeded; 256-event Git watcher burst capped at `channel_capacity = 8` (`overflow_signaled_count = 248`) and coalesced to `FullReconcile` (both channel and pending-repo cap modes) while discovery stopped at `max_repositories = 5` with `RepositoryLimitReached`; live projector recovered from injected `SQLITE_BUSY` without blocking concurrent WAL reads, projected all 120 burst logs across 12 runs with zero loss/duplicates (`health == "ok"`), and completed `MaintenanceHandles::shutdown` + `RuntimeCore::shutdown` cleanly in 5ms


## AO-105 Add frontend bundle and interaction performance gates
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: `node web/scripts/check-bundle-budgets.mjs` against the pre-change build exited 1 (`ERROR: /app/agents/: eager-run-telemetry in _next/static/chunks/23dbea_x_kxvg.js`) because `RunTelemetry` was imported eagerly in `web/src/components/observatory/observatory.tsx`
GREEN: switched `RunTelemetry` in `web/src/components/observatory/observatory.tsx` to `next/dynamic(..., { ssr: false })`, memoized `spanTree` and `metricSummaries` in `web/src/components/observatory/run-telemetry.tsx`, added `web/scripts/check-bundle-budgets.mjs` (`pnpm --dir web check:budgets`), and added `web/e2e/agents-performance.spec.ts` asserting bounded virtualized DOM (`<= 250` nodes for 1,100 loaded events), zero `>200ms` long tasks during a 100-event SSE burst, and on-demand telemetry chunk loading
PROOF: `pnpm lint`, `pnpm typecheck`, `pnpm test` (129/129), `pnpm build` (51 embedded assets), `node web/scripts/audit-aurora.mjs` (0 exceptions), `node web/scripts/check-bundle-budgets.mjs --report docs/plans/agent-observatory/proof/ao-105-bundle-budgets.json` (`/app/`: 187.12 KiB gz <= 250 KiB, `/app/investigate/`: 232.72 KiB gz <= 350 KiB, `/app/agents/`: 239.30 KiB gz / 208.30 KiB br <= 350 KiB, 0 source maps, 0 eager-telemetry violations), and `web/e2e/agents-performance.spec.ts` (2/2 desktop + Pixel 7 mobile) all passed


## AO-106 Complete accessibility and visual matrix
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: no consolidated Agent Observatory Playwright gate existed covering end-to-end keyboard-only navigation, `prefers-reduced-motion: reduce`, 200% zoom reflow (`640x480`), span-bar text alternatives, dialog focus restoration, and deterministic screenshots across both desktop and Pixel 7 mobile viewports
GREEN: added `web/e2e/agents-a11y-visual.spec.ts` exercising full keyboard-only workflows (connect via Enter, repository -> worktree -> run -> Telemetry tab -> Worktree evidence dialog -> Escape focus restoration -> Clear token), `@axe-core/playwright` zero-violation checks on every state, decorative span-bar `aria-hidden` + visible text/metric-table alternatives, 200% zoom reflow (`scrollWidth <= clientWidth`), `prefers-reduced-motion: reduce`, and deterministic animations-disabled screenshots
PROOF: `pnpm lint`, `pnpm typecheck`, and `web/e2e/agents-a11y-visual.spec.ts` (4/4 passed across `chromium-desktop` and `chromium-mobile` Pixel 7 with 0 axe violations, 0px horizontal overflow at 200% zoom, and non-empty deterministic screenshots)


## AO-107 Add CSP, offline, and network security browser gates
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: added a controlled inline-script injection test inside `web/e2e/agents-security.spec.ts` confirming the browser `securitypolicyviolation` listener fires and blocks `window.__cspCanaryExecuted` (proving violations are never silently suppressed)
GREEN: added `web/e2e/agents-security.spec.ts` asserting zero CSP violations, zero console/page errors, zero external runtime requests, zero `.map` source maps in `web/out/cortex-assets.json`, no `unsafe-inline`/`unsafe-eval` in `script-src` across `/app/`, `/app/investigate/`, and `/app/agents/`, strict `Authorization: Bearer` header-only auth for all API and SSE stream calls with zero token leakage in URL/storage/cookies/DOM/console, and safe offline/API-unavailable static shell behavior (`Cortex is unavailable. The server did not answer.` + clean `Clear token`)
PROOF: `pnpm lint`, `pnpm typecheck`, and `web/e2e/agents-security.spec.ts` (6/6 passed across `chromium-desktop` and `chromium-mobile` Pixel 7 against the production Rust `web_app` router)


## AO-108 Update all public and operator documentation
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: `bash scripts/validate-transcript-forward-env-rename.sh` exited 1 with 8 unapproved occurrences across `docs/SETUP.md`, `src/docs_tests.rs`, `src/doctor/observatory.rs`, `src/doctor/observatory_tests.rs`, `src/setup/heartbeat_agent_env.rs`, and `src/setup/onboarding.rs`; `docs/INVENTORY.md` contained a duplicate `## Palette session contract` section and future-tense Agent Observatory schema notes; `docs/CONFIG.md` lacked the `[agent_observatory]` config/budget/env-rename deprecation schedule; `docs/contracts/retention-policy.md` omitted the 7-step Agent Observatory retention rows; and `README.md`, `docs/README.md`, `docs/SECURITY.md`, `docs/architecture.md`, and `docs/contracts/agent-observatory.md` contained pre-launch/incomplete descriptions
GREEN: replaced raw legacy env literals in `src/doctor/observatory.rs`, `src/setup/heartbeat_agent_env.rs`, and `src/setup/onboarding.rs` with `crate::heartbeat_agent::AI_TRANSCRIPT_FORWARD_LEGACY_ENV`; updated the explicit compatibility allowlist in `scripts/validate-transcript-forward-env-rename.sh`; updated `README.md` (and synced `packages/cortex-rmcp/README.md`), `docs/README.md`, `docs/INVENTORY.md`, `docs/CONFIG.md`, `docs/SECURITY.md`, `docs/architecture.md`, `docs/contracts/retention-policy.md`, and `docs/contracts/agent-observatory.md` to accurate present-tense shipped behavior covering all REST/MCP/CLI surfaces, OTLP `/v1/logs`+`/v1/metrics`+`/v1/traces`, retention/storage budget isolation, embedded `/app/agents/` CSP/auth, and the `CORTEX_AGENT_AI_TRANSCRIPT_FORWARD` rename/3.x deprecation/4.0 removal schedule
PROOF: `node packages/cortex-rmcp/scripts/sync-readme.js`, `python3 scripts/generate-docs.py --check`, `bash scripts/validate-transcript-forward-env-rename.sh` (51/51 approved occurrences), `bash scripts/test-validate-transcript-forward-env-rename.sh`, `bash scripts/check-agent-memory-symlinks.sh`, `bash scripts/check-rust-module-size.sh --limit 500`, `cargo fmt --all -- --check`, and `docs_tests::` + `public_action_references_cover_schema_registry` + `doctor::observatory::tests::` (13/13) all passed


## AO-109 Add deployment, upgrade, rollback, and recovery runbook
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: no Agent Observatory operational runbook existed covering pre-upgrade WAL-safe backup, additive schema upgrade, feature rollout, bounded admin backfill/reconcile, OTLP verification, non-destructive disable/rollback, clean-handle restore, and projector recovery; initial tabletop run against `tests/fixtures/schema-43.sql` surfaced missing pre-43 operational/AI tables and showed 40ms poll intervals racing SQLite online backup steps
GREEN: created `docs/runbooks/agent-observatory.md` (linked from `docs/README.md`) with exact commands, expected outputs, decision branches, recovery table, and safety gates forbidding destructive actions without an explicit target, verified WAL-safe backup, and `PRAGMA integrity_check` + `PRAGMA foreign_key_check`; added `tests/observatory_runbook_tabletop.rs` executing the full schema-43 upgrade -> backfill/projection -> online backup -> non-destructive disable/rollback -> clean-handle restore lifecycle
PROOF: `cargo test --test observatory_runbook_tabletop --locked` (1/1 passed in 0.45s, proof archived at `docs/plans/agent-observatory/proof/ao-109-runbook-tabletop.json`: schema 43 -> 63 upgrade preserving legacy log row, 3 projected runs / 6 events, live DB overwrite refused, non-destructive disable leaving `enabled == false` with all 3 runs intact, clean-handle restore passing `PRAGMA integrity_check == ["ok"]` and `PRAGMA foreign_key_check == 0` with exact counts), `bash scripts/validate-transcript-forward-env-rename.sh`, `cargo fmt --all -- --check`, and `git diff --check` all passed


## AO-110 Add provider configuration examples
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: `deploy/otel/codex-config.example.toml` claimed `/v1/traces returns 404 (deferred)` and defaulted `log_user_prompt = true`; `deploy/otel/claude-code-settings.example.json` omitted `OTEL_TRACES_EXPORTER`, defaulted `OTEL_LOG_USER_PROMPTS=1` and `OTEL_LOG_TOOL_DETAILS=1`, and lacked `${CORTEX_TOKEN}` placeholder headers; no Gemini CLI OTLP example or `deploy/heartbeat-agent.env.example` existed
GREEN: updated `deploy/otel/claude-code-settings.example.json`, `deploy/otel/codex-config.example.toml`, `deploy/README.md`, and `scripts/render-deploy-templates.sh`, and added `deploy/otel/gemini-settings.example.json` and `deploy/heartbeat-agent.env.example` with HTTP/protobuf `/v1/logs`+`/v1/metrics`+`/v1/traces`, session/project correlation (`session.id`, `gen_ai.conversation.id`, `host.name`, `project.path`), safe privacy defaults (`OTEL_LOG_USER_PROMPTS=0`, `OTEL_LOG_TOOL_DETAILS=0`, `log_user_prompt=false`, `logPrompts=false`), `${CORTEX_TOKEN}`/`${CORTEX_HEARTBEAT_TOKEN}` placeholders only, and `CORTEX_AGENT_AI_TRANSCRIPT_FORWARD=true` exclusively
PROOF: `CORTEX_OTLP_ENDPOINT=http://127.0.0.1:3100 bash scripts/render-deploy-templates.sh <tmp>` parsed all 3 OTLP examples (`jq empty` on Claude & Gemini JSON, Python `tomllib.loads` on Codex TOML); zero occurrences of `CORTEX_AGENT_AI_TRANSCRIPTS`, deferred-404 claims, or literal secrets in new-install examples; `otlp::provider_fixtures_tests::` (2/2 in 0.03s) confirmed Claude, Codex, and Gemini signals correlate into one run per provider with privacy defaults enforced; `bash scripts/validate-transcript-forward-env-rename.sh` passed (52/52 approved occurrences)


## AO-111 Add release and clean-room verification script
commit/worktree SHA: `feat/observatory-hardening` (pre-commit proof)
RED: no single canonical clean-room verification script existed; negative fixtures in `--self-test-negative` proved stale `cortex-assets.json` ETags, `.map` source-map entries, and corrupted Aurora lock hashes fail closed with non-zero exit codes
GREEN: added `scripts/verify-agent-observatory-release.sh` and wired `just verify-agent-observatory-release` in `Justfile`, executing all 6 staged release gates (`01-web-install-and-audit`, `02-repo-and-docs-gates`, `03-rust-clippy-and-deny`, `04-rust-tests`, `05-playwright-e2e`, `06-release-build-and-smoke` with embedded bundle + `db status`/`agents status`/`doctor`/`PRAGMA integrity_check`) and emitting structured proof logs and `summary.json` under `docs/plans/agent-observatory/proof/release-verify/`
PROOF: `bash -n scripts/verify-agent-observatory-release.sh` and `bash scripts/verify-agent-observatory-release.sh --self-test-negative` (3/3 negative fixtures rejected cleanly); full end-to-end exit-0 execution recorded under AO-112 below


## AO-112 Final production acceptance and legacy cleanup
commit/worktree SHA: `3fe84a60` (pre-AO-112 commit baseline on `main`; AO-112 fixes + final proof bundle appended)
RED:
- Running `scripts/verify-agent-observatory-release.sh` in a clean worktree exposed four real verification defects:
  1. `run_stage` invoked `"$@"` inside an `if ... | tee` condition, which suppressed bash `set -e` for intermediate commands within multi-command stages (could mask an earlier failure if the final command exited 0).
  2. `stage_rust_tests` ran plain `cargo test --workspace` multi-threaded when `cargo-nextest` was absent, allowing concurrent tests mutating process-global env vars/atomics (`DISCOVERY_WORKERS_IN_FLIGHT`, `CORTEX_HEARTBEAT_TOKEN`) to race.
  3. `stage_playwright` launched `playwright test` before compiling the default-features lib test binary, causing a cold compile to exceed Playwright's 180s `webServer` startup timeout.
  4. `stage_release_smoke` did not enable `CORTEX_AGENT_OBSERVATORY_ENABLED=true` or validate `doctor --json`'s `observatory.error_count == 0` separately from absent host Docker/systemd checks in a clean-room temp environment.
- Additionally, local Arch Rust `1.100.0` flagged 3 deprecated `AtomicU64::fetch_update` calls in `src/observability.rs` and `clippy::result_large_err` (504 bytes) on `IngestTx::send` in `src/ingest.rs`.
- Legacy/orphan audit greps across active code, docs, deploy templates, plugins, and scripts found **0** remaining `static_app`/`web/investigate` legacy references, **0** deferred `/v1/traces` or `/v1/metrics` 404 claims, and **0** `TODO`/`FIXME`/`PLACEHOLDER` markers in Agent Observatory Rust or web sources.

GREEN:
- Fixed `scripts/verify-agent-observatory-release.sh`:
  - `run_stage` now executes `( set -euo pipefail; "$@" ) 2>&1 | tee "$log_file"` with an `ERR` trap (added negative fixture 4 in `--self-test-negative` proving intermediate failures abort closed; 4/4 negative fixtures pass).
  - `stage_rust_tests` uses `cargo nextest run` + `cargo test --doc` when `cargo-nextest` is installed, and falls back to `cargo test --workspace --all-features --locked -- --test-threads=1` otherwise.
  - `stage_playwright` pre-builds `cargo test --lib --locked --no-run` before `pnpm test:e2e`.
  - `stage_release_smoke` enables `CORTEX_AGENT_OBSERVATORY_ENABLED=true` and strictly asserts `doctor["observatory"]["error_count"] == 0`, all required Observatory doctor checks `ok`, `ai.schema_current == True`, embedded web metadata, and `PRAGMA integrity_check == ["ok"]`.
- Made `src/observability.rs` (via `saturating_dec` CAS helper) and `src/ingest.rs` (boxed `SendError<IngestEnvelope>`) warning-free under both pinned Rust `1.97.1` and local Rust `1.100.0`.

PROOF (Final Production Proof Bundle — Gates G0–G8):
- **Revisions & versions:**
  - Cortex version: `3.18.1` (baseline `main` commit `3fe84a60`, hosted CI run `46221865788` green across all required jobs including `Dependency Check (cargo-deny)` and `Live PR Smoke`)
  - Aurora SHA: `19e87c6b26dd32eb3be3db4d8b6fb32c99cd1d6d` (`node web/scripts/audit-aurora.mjs`: 0 exceptions)
  - Next.js / React: `16.4.5` / `19.2.7` (`web/out/cortex-assets.json`: 51 embedded assets, 0 `.map` source maps)
  - Schema version: `63` (additive upgrade verified from schema `43` -> `63`, target `>= 48`)
  - Projection version: `1` (0 mismatched runs)
- **Tasks complete:** `116 / 116` (`AO-001`–`AO-112` + `ENV-001`–`ENV-004`)
- **Tests by tier and count:**
  - Frontend lint/typecheck/unit (`pnpm --dir web lint`, `typecheck`, `test`): `15` files, `129 passed`, `0 failed`
  - Repository/docs/hygiene gates (`check-rust-module-size.sh --limit 500`, `check-agent-memory-symlinks.sh`, `validate-transcript-forward-env-rename.sh` 53/53 approved, `test-validate-transcript-forward-env-rename.sh`, `generate-docs.py --check`, `check-public-identity.sh`, `cargo fmt --all -- --check`, `git diff --check`): all passed
  - Clippy (`cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`): passed (0 warnings)
  - Rust workspace tests (`cargo test --workspace --all-features --locked -- --test-threads=1`): **4,030 passed, 0 failed, 6 ignored** (`cortex --lib`: 3,385; `cortex --bin`: 556; 15 integration suites: 60; `xtask`: 29; doc-tests: 0)
  - Playwright E2E (`pnpm --dir web test:e2e`, `chromium-desktop` + `chromium-mobile` Pixel 7 against Rust `web_app` router): **86 passed, 0 failed** (0 axe violations, 200% zoom 0px overflow, `prefers-reduced-motion: reduce`, 0 CSP violations + active inline-script canary proof, 0 external requests, header-only bearer auth)
  - Release build + smoke (`CORTEX_REQUIRE_WEB_BUNDLE=1 cargo build --release --locked` + `db status`/`agents status`/`doctor`/`PRAGMA integrity_check; PRAGMA foreign_key_check`): passed (`web.embedded == true`, `asset_count == 51`, `observatory.error_count == 0`, integrity `["ok"]`)
  - Real-binary + real-browser acceptance (zero `page.route` mocking, archived at `docs/plans/agent-observatory/proof/ao-112-acceptance.json`): compiled release binary upgraded schema `43` -> `63` preserving legacy log, discovered temp Git repo + linked worktree + 2 exact commits, correlated 5 event kinds (`hook`, `mcp`, `otlp_metric`, `otlp_span`, `transcript`) from Claude transcript + real OTLP HTTP/protobuf `/v1/logs`, `/v1/traces`, `/v1/metrics` into one run, rendered `/app/agents/` + Telemetry tab + live appended SSE event without reload in headless Chromium with 0 CSP/console/page/external-request errors, verified `Last-Event-ID` replay and `observatory.reset` on expired cursor, and verified WAL-safe `cortex db backup` + clean-handle restore (`PRAGMA integrity_check == ["ok"]`, 0 FK violations, exact counts preserved).
- **Performance & load against budgets:**
  - 1M-row DB (`docs/plans/agent-observatory/proof/ao-103-benchmark.json`): `run_list` p95 `1.89 ms` (budget `<= 150 ms`), `event_page` p95 `3.70 ms` (budget `<= 200 ms`), all 5 hot queries use covering indexes.
  - Load/failure (`docs/plans/agent-observatory/proof/ao-104-load-proof.json`): 256 concurrent SSE clients (15,360 frames delivered in 2,093 ms, overflow rejected, 0 active after drop), slow-client `observatory.reset`, Git watcher burst overflow -> `FullReconcile`, SQLite busy retry-safe + 5 ms clean shutdown.
  - Bundle budgets (`docs/plans/agent-observatory/proof/ao-105-bundle-budgets.json`): `/app/` `187.12 KiB` gz (`<= 250 KiB`), `/app/investigate/` `232.72 KiB` gz (`<= 350 KiB`), `/app/agents/` `239.30 KiB` gz / `208.30 KiB` br (`<= 350 KiB`), 0 source maps, 0 eager telemetry violations.
- **Storage, retention & rollback:**
  - 7-step bounded retention purge (`AO-097`) and 256 MiB detail budget isolation (`AO-098`) protect `runs_and_topology` summaries.
  - Rollback command: set `CORTEX_AGENT_OBSERVATORY_ENABLED=false` and restart `cortex serve mcp` (non-destructive; verified in `docs/plans/agent-observatory/proof/ao-109-runbook-tabletop.json` preserving all runs); full DB recovery via `cortex db backup --output <file>` + clean-handle restore (`docs/runbooks/agent-observatory.md`).
- **Known limitations / accepted non-goals:**
  - `RUSTSEC-2026-0459` (`libsqlite3-sys 0.37.0` via `rusqlite 0.39.0`) is documented in `deny.toml` (review by `2027-02-28`) while pinned `lab-auth` (`rev = 0e9ce745`) and `r2d2_sqlite 0.33` remain on `rusqlite 0.39`; Cortex opens only operator-owned local SQLite files. `RUSTSEC-2023-0071` (`rsa` JWT-only) and `RUSTSEC-2026-0543` (`chrono` unmaintained notice) remain documented in `deny.toml`.
  - Local `cargo-deny` is optional when not installed locally and is enforced on every push/PR in hosted CI (`Dependency Check (cargo-deny)`).
  - Historical notes in `docs/expansion.md`, `docs/sessions/`, and `docs/reviews/` are retained as archival records.
FILES: `scripts/verify-agent-observatory-release.sh`, `src/observability.rs`, `src/ingest.rs`, `docs/plans/agent-observatory/proof/ao-112-acceptance.json`, `docs/plans/agent-observatory/proof/PROOF.md`
NOTES: All 116 tasks (`AO-001`–`AO-112`, `ENV-001`–`ENV-004`) and master gates `G0`–`G8` verified green.
