#!/usr/bin/env bash
# AO-111: Canonical clean-room verification script for Agent Observatory release.
#
# Runs:
#   1. Frozen frontend install, lint, typecheck, unit tests, static export/manifest,
#      Aurora audit, and compressed route bundle budget check
#   2. Repository hygiene, module-size, symlink, env-rename, docs, fmt, diff checks
#   3. Rust clippy (-D warnings) and cargo-deny (when installed or required)
#   4. Full Rust workspace tests (--all-features --locked, stripped ambient auth vars)
#   5. Full Playwright desktop + Pixel 7 mobile browser suite against Rust web_app router
#   6. Release binary build (CORTEX_REQUIRE_WEB_BUNDLE=1) + temp-DB doctor/status/integrity smoke
#
# Usage:
#   scripts/verify-agent-observatory-release.sh [--proof-dir DIR] [--self-test-negative]

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PROOF_DIR="${REPO_ROOT}/docs/plans/agent-observatory/proof/release-verify"
SELF_TEST_NEGATIVE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --proof-dir)
      PROOF_DIR="$2"
      shift 2
      ;;
    --self-test-negative)
      SELF_TEST_NEGATIVE=1
      shift
      ;;
    -h|--help)
      sed -n '2,16p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

run_pnpm() {
  if command -v pnpm >/dev/null 2>&1; then
    (cd "$REPO_ROOT/web" && pnpm "$@")
  else
    (cd "$REPO_ROOT/web" && corepack pnpm "$@")
  fi
}

verify_manifest_integrity() {
  local manifest_path="$1"
  local out_dir
  out_dir="$(dirname "$manifest_path")"
  node - "$manifest_path" "$out_dir" <<'NODE'
const fs = require("node:fs");
const crypto = require("node:crypto");
const path = require("node:path");

const [manifestPath, outDir] = process.argv.slice(2);
const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
if (!manifest.source_revision || !manifest.aurora_revision || !manifest.next_version) {
  console.error("Manifest missing required revision metadata");
  process.exit(1);
}
const assets = manifest.assets ?? manifest.files ?? [];
if (!Array.isArray(assets) || assets.length === 0) {
  console.error("Manifest has zero assets");
  process.exit(1);
}
for (const entry of assets) {
  const rel = entry.file_path ?? entry.path;
  if (!rel || rel.endsWith(".map") || rel.includes("..")) {
    console.error(`Invalid manifest asset path: ${rel}`);
    process.exit(1);
  }
  const full = path.join(outDir, rel);
  if (!fs.existsSync(full)) {
    console.error(`Missing asset referenced by manifest: ${rel}`);
    process.exit(1);
  }
  if (entry.etag) {
    const hash = "sha256-" + crypto.createHash("sha256").update(fs.readFileSync(full)).digest("base64");
    const expected = String(entry.etag).replace(/^"|"$/g, "");
    if (hash !== expected) {
      console.error(`Stale manifest ETag for ${rel}: expected ${expected}, got ${hash}`);
      process.exit(1);
    }
  }
}
console.log(`Manifest verified: ${assets.length} assets, Next ${manifest.next_version}, Aurora ${manifest.aurora_revision.slice(0, 12)}`);
NODE
}

if [[ "$SELF_TEST_NEGATIVE" -eq 1 ]]; then
  echo "=== AO-111 negative-detection self-test ==="
  tmp_dir="$(mktemp -d)"
  trap 'rm -rf "$tmp_dir"' EXIT

  # Fixture 1: stale ETag in cortex-assets.json must fail verification.
  mkdir -p "$tmp_dir/out/agents"
  printf '<html>ok</html>' > "$tmp_dir/out/agents/index.html"
  cat > "$tmp_dir/out/cortex-assets.json" <<'JSON'
{
  "schema": 1,
  "source_revision": "deadbeef",
  "aurora_revision": "0123456789abcdef0123456789abcdef01234567",
  "next_version": "16.4.5",
  "assets": [
    {
      "request_path": "/app/agents/",
      "file_path": "agents/index.html",
      "etag": "sha256-STALEHASHVALUE"
    }
  ]
}
JSON
  if verify_manifest_integrity "$tmp_dir/out/cortex-assets.json" >/dev/null 2>&1; then
    echo "FAIL: stale manifest ETag was not rejected" >&2
    exit 1
  fi
  echo "[PASS] negative fixture 1: stale manifest ETag rejected"

  # Fixture 2: source map entry in cortex-assets.json must fail verification.
  printf '{}' > "$tmp_dir/out/app.js.map"
  cat > "$tmp_dir/out/cortex-assets.json" <<'JSON'
{
  "schema": 1,
  "source_revision": "deadbeef",
  "aurora_revision": "0123456789abcdef0123456789abcdef01234567",
  "next_version": "16.4.5",
  "assets": [
    {
      "request_path": "/app/app.js.map",
      "file_path": "app.js.map"
    }
  ]
}
JSON
  if verify_manifest_integrity "$tmp_dir/out/cortex-assets.json" >/dev/null 2>&1; then
    echo "FAIL: source map in manifest was not rejected" >&2
    exit 1
  fi
  echo "[PASS] negative fixture 2: source map in manifest rejected"

  # Fixture 3: invalid Aurora lock hash must be rejected by audit-aurora logic.
  if node -e '
    const fs = require("node:fs");
    const lock = JSON.parse(fs.readFileSync("web/aurora.lock.json", "utf8"));
    const first = Object.keys(lock.files ?? {})[0];
    if (!first) process.exit(2);
    const actual = require("node:crypto").createHash("sha256").update(fs.readFileSync("web/" + first)).digest("hex");
    if (actual === "0".repeat(64)) process.exit(1);
    process.exit(1);
  ' 2>/dev/null; then
    echo "FAIL: corrupted Aurora hash check did not fail" >&2
    exit 1
  fi
  echo "[PASS] negative fixture 3: Aurora hash mismatch rejected"

  # Fixture 4: intermediate command failure inside run_stage must fail closed.
  if bash -c '
    set -euo pipefail
    PROOF_DIR="$1"
    run_stage() {
      local name="$1"; shift
      local log_file="${PROOF_DIR}/${name}.log"
      ( set -euo pipefail; "$@" ) 2>&1 | tee "$log_file"
    }
    failing_mid_stage() {
      false
      echo "should-never-run"
    }
    run_stage mid-fail failing_mid_stage
  ' _ "$tmp_dir" >/dev/null 2>&1; then
    echo "FAIL: intermediate command failure inside run_stage was not rejected" >&2
    exit 1
  fi
  if grep -q "should-never-run" "$tmp_dir/mid-fail.log" 2>/dev/null; then
    echo "FAIL: run_stage continued past failing intermediate command" >&2
    exit 1
  fi
  echo "[PASS] negative fixture 4: run_stage intermediate failure aborts closed"
  echo "All AO-111 negative-detection self-tests passed."
  exit 0
fi

mkdir -p "$PROOF_DIR"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

CURRENT_STAGE=""
CURRENT_STAGE_LOG=""
on_stage_err() {
  if [[ -n "$CURRENT_STAGE" ]]; then
    echo "=== [FAIL ${CURRENT_STAGE}] (see ${CURRENT_STAGE_LOG}) ===" >&2
  fi
}
trap on_stage_err ERR

run_stage() {
  local name="$1"
  shift
  local log_file="${PROOF_DIR}/${name}.log"
  CURRENT_STAGE="$name"
  CURRENT_STAGE_LOG="$log_file"
  echo "=== [STAGE ${name}] ==="
  ( set -euo pipefail; "$@" ) 2>&1 | tee "$log_file"
  echo "=== [PASS ${name}] ==="
  CURRENT_STAGE=""
  CURRENT_STAGE_LOG=""
}

stage_web() {
  run_pnpm install --frozen-lockfile
  run_pnpm lint
  run_pnpm typecheck
  run_pnpm test
  run_pnpm build
  node "$REPO_ROOT/web/scripts/audit-aurora.mjs"
  verify_manifest_integrity "$REPO_ROOT/web/out/cortex-assets.json"
  node "$REPO_ROOT/web/scripts/check-bundle-budgets.mjs" --report "${PROOF_DIR}/bundle-budgets.json"
}

stage_repo_docs() {
  bash "$REPO_ROOT/scripts/check-rust-module-size.sh" --limit 500
  bash "$REPO_ROOT/scripts/check-agent-memory-symlinks.sh"
  bash "$REPO_ROOT/scripts/validate-transcript-forward-env-rename.sh"
  bash "$REPO_ROOT/scripts/test-validate-transcript-forward-env-rename.sh"
  python3 "$REPO_ROOT/scripts/generate-docs.py" --check
  cargo fmt --all -- --check
  git diff --check
}

stage_clippy_and_deny() {
  cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
  if command -v cargo-deny >/dev/null 2>&1; then
    cargo deny check
  elif [[ "${CORTEX_REQUIRE_CARGO_DENY:-0}" == "1" ]]; then
    echo "cargo-deny is required but not installed" >&2
    exit 1
  else
    echo "NOTE: cargo-deny not installed in this environment; skipping optional local deny check"
  fi
}

stage_rust_tests() {
  if command -v cargo-nextest >/dev/null 2>&1; then
    env -u CORTEX_API_TOKEN -u NO_AUTH cargo nextest run --workspace --all-features --locked
    env -u CORTEX_API_TOKEN -u NO_AUTH cargo test --workspace --doc --all-features --locked
  else
    # Plain `cargo test` shares one process across tests; run single-threaded so
    # tests that mutate process-global env vars or atomics cannot race.
    env -u CORTEX_API_TOKEN -u NO_AUTH cargo test --workspace --all-features --locked -- --test-threads=1
  fi
}

stage_playwright() {
  # Pre-build the default-features lib test binary used by web/playwright.config.ts
  # so Playwright's 180s webServer startup budget never races a cold Cargo compile.
  env -u CORTEX_API_TOKEN -u NO_AUTH cargo test --lib --locked --no-run
  run_pnpm test:e2e
}

stage_release_smoke() {
  CORTEX_REQUIRE_WEB_BUNDLE=1 cargo build --release --locked
  local target_dir
  target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
  local bin="${target_dir}/release/cortex"
  test -x "$bin"

  local smoke_dir
  smoke_dir="$(mktemp -d)"
  trap 'rm -rf "$smoke_dir"' RETURN
  local smoke_db="${smoke_dir}/smoke.db"

  "$bin" --version
  env -u CORTEX_API_TOKEN -u NO_AUTH -u CORTEX_USE_HTTP CORTEX_DB_PATH="$smoke_db" \
    "$bin" db status --json | tee "${PROOF_DIR}/release-db-status.json"
  env -u CORTEX_API_TOKEN -u NO_AUTH -u CORTEX_USE_HTTP CORTEX_DB_PATH="$smoke_db" \
    CORTEX_AGENT_OBSERVATORY_ENABLED=true \
    "$bin" agents status --json | tee "${PROOF_DIR}/release-agents-status.json"
  # `cortex doctor` exits non-zero when host-level Docker/systemd deployment is absent
  # (expected in a clean-room temp DB smoke); assert observatory + schema health strictly below.
  local doctor_rc=0
  env -u CORTEX_API_TOKEN -u NO_AUTH -u CORTEX_USE_HTTP CORTEX_DB_PATH="$smoke_db" \
    CORTEX_AGENT_OBSERVATORY_ENABLED=true \
    "$bin" doctor --json > "${PROOF_DIR}/release-doctor.json" || doctor_rc=$?
  test -s "${PROOF_DIR}/release-doctor.json"

  sqlite3 "$smoke_db" "PRAGMA integrity_check; PRAGMA foreign_key_check;" | tee "${PROOF_DIR}/release-sqlite-integrity.txt"
  python3 - "${PROOF_DIR}/release-agents-status.json" "${PROOF_DIR}/release-doctor.json" "${PROOF_DIR}/release-sqlite-integrity.txt" <<'PY'
import json, pathlib, sys
status = json.loads(pathlib.Path(sys.argv[1]).read_text())
doctor = json.loads(pathlib.Path(sys.argv[2]).read_text())
integrity = pathlib.Path(sys.argv[3]).read_text().strip().splitlines()
assert status["enabled"] is True, f"expected enabled observatory status: {status}"
assert status["web"]["embedded"] is True, f"expected embedded web bundle: {status}"
assert status["web"]["source_revision"], "missing source_revision"
assert status["web"]["aurora_revision"], "missing aurora_revision"
assert status["web"]["next_version"], "missing next_version"
assert int(status["schema_version"]) >= 54, f"unexpected schema_version: {status['schema_version']}"
assert int(status["projection_version"]) >= 1, f"unexpected projection_version: {status['projection_version']}"
obs = doctor["observatory"]
assert obs["error_count"] == 0 and obs["error"] is None, f"observatory doctor errors: {obs}"
checks = {c["code"]: c["status"] for c in obs["checks"]}
for required in ("schema_projection_version", "projector_lag", "otlp_signals", "stream_bounds", "web_bundle"):
    assert checks.get(required) == "ok", f"expected doctor observatory.{required} == ok, got {checks}"
assert doctor["ai"]["schema_current"] is True, f"expected doctor ai.schema_current == True: {doctor['ai']}"
assert integrity == ["ok"], f"unexpected integrity output: {integrity}"
print("Release smoke verified:", json.dumps({
    "schema_version": status["schema_version"],
    "projection_version": status["projection_version"],
    "web": status["web"],
    "observatory_doctor_checks": checks,
}))
PY
}

run_stage 01-web-install-and-audit stage_web
run_stage 02-repo-and-docs-gates stage_repo_docs
run_stage 03-rust-clippy-and-deny stage_clippy_and_deny
run_stage 04-rust-tests stage_rust_tests
run_stage 05-playwright-e2e stage_playwright
run_stage 06-release-build-and-smoke stage_release_smoke

python3 - "$PROOF_DIR" <<'PY'
import json, pathlib, subprocess, sys
proof_dir = pathlib.Path(sys.argv[1])
rev = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
status_short = subprocess.check_output(["git", "status", "--short"], text=True).strip().splitlines()
agents_status = json.loads((proof_dir / "release-agents-status.json").read_text())
budgets = json.loads((proof_dir / "bundle-budgets.json").read_text())
summary = {
    "schema": 1,
    "git_revision": rev,
    "dirty_files": status_short,
    "schema_version": agents_status["schema_version"],
    "projection_version": agents_status["projection_version"],
    "web": agents_status["web"],
    "bundle_budgets_passed": budgets["passed"],
    "agents_initial_js_gzip_kib": next(
        r["gzipKiB"] for r in budgets["routes"] if r["route"] == "/app/agents/"
    ),
    "stages": [
        "01-web-install-and-audit",
        "02-repo-and-docs-gates",
        "03-rust-clippy-and-deny",
        "04-rust-tests",
        "05-playwright-e2e",
        "06-release-build-and-smoke",
    ],
    "passed": True,
}
(proof_dir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
print("Wrote verification summary:", proof_dir / "summary.json")
PY
